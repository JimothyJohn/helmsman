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
//!   and only once the record says "stopped": a restart the node plans
//!   never starts the program (T0, decided 2026-11-30), nor does a power
//!   cut right after it.
//! - No boot starts the program (the owner, A1, 2026-11-30): after any boot
//!   it is loaded and stopped until Run. The record's flag is still kept
//!   honest, for autostart later (card `skipper-autostart`): at every boot,
//!   a record that says running is never one after a Stop that was said to
//!   be saved, nor after a crash that was written down, and its program is
//!   the one that ran or was being started.
//! - `Ask::DeployMap` is a deploy on a new I/O list (J0): the program and
//!   the list in one frame, recorded as stopped, then a restart. It comes
//!   back with both loaded and stopped until Run.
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
use helmsman_nodecore::restart::{Cause, Reason, cause};
use helmsman_nodecore::runstate::{Boot, OnFlash, RunState, Why, before_compile};
use helmsman_nodecore::sequence::{
    ANSWER_KEEP_MS, Answer, Ask, Compiled, Done, Refused, START_BURST, START_EVERY_MS, Save, Sequence, Step,
    Ticket, What,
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

/// How a planned reset ends: as planned, or in a watchdog or a power cut
/// at that moment. A panic there is a software reset, as planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtReset {
    Resets,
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
    /// The I/O list the devices were made from (the stored one, read at
    /// boot: only a boot changes it), the list the program in memory was
    /// compiled against, and the one the program put aside was.
    live_list: Option<String>,
    loaded_list: Option<String>,
    before_list: Option<String>,
    texts: BTreeMap<Ticket, String>,
    /// The I/O list a deploy on a new list brings.
    maps: BTreeMap<Ticket, String>,
    open: BTreeMap<Ticket, (Ask, usize)>,
    /// The latest tickets answered since boot, with their answer and
    /// whether it has gone from the log since: an answer is given once.
    given: std::collections::VecDeque<(Ticket, Answer, bool)>,
    under_way: Option<Step>,
    /// A download runs; an update was taken up and has not ended.
    fetching: bool,
    updating: bool,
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
    /// `Some(false)` is a node left running: no boot starts it, so it is
    /// booted and Run is pressed, and then flash is as it was, records 1
    /// and 2, which is what such a node holds. Nothing it did is counted.
    fn new(record: Option<bool>) -> Self {
        let slots = || {
            let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
            if let Some(stopped) = record {
                encode("old", OLD, "# old\n", false, 1, &mut slots[0]).unwrap();
                encode("p", &source(0), "# map\n", stopped, 2, &mut slots[1]).unwrap();
            }
            slots
        };
        let mut n = Self::of(slots(), record);
        if record == Some(false) {
            assert!(!n.seq.scans(), "a boot started it");
            assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
            n.slots = slots();
            assert_eq!(n.found().recorded(), Some(false));
            n.answers.clear();
            (n.writes, n.starts_asked) = (0, 0);
            n.landed_start = None;
        }
        n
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
            live_list: None,
            loaded_list: None,
            before_list: None,
            texts: BTreeMap::new(),
            maps: BTreeMap::new(),
            open: BTreeMap::new(),
            given: std::collections::VecDeque::new(),
            under_way: None,
            fetching: false,
            updating: false,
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
            let cause = cause(up.reason);
            self.crashed |= cause == Cause::Other;
            let found = self.found();
            self.honest(&found);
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
        self.live_list = choose(&self.slots[0], &self.slots[1]).map(|s| s.map);
        self.loaded_list = self.loaded.as_ref().and(self.live_list.clone());
        (self.before, self.before_list, self.under_way) = (None, None, None);
        (self.fetching, self.updating) = (false, false);
        self.texts.clear();
        // Tickets start again at every boot.
        self.maps.clear();
        self.open.clear();
        self.given.clear();
        (self.driven, self.quiet) = (false, true);
        assert!(!self.seq.scans(), "a boot started it: {cause:?}, {found:?}");
        self.look();
        self.scan();
    }

    /// A record a boot finds that says running is one autostart could
    /// start (A2, later): never after a saved Stop or a crash written down,
    /// and only with what ran or was being started.
    fn honest(&self, found: &Found) {
        let Found::Good(s) = found else { return };
        if s.stopped || s.source.is_empty() {
            return;
        }
        assert!(!self.stop_saved, "a stop acknowledged as saved did not hold");
        assert!(!self.crash_saved, "a crash written down did not hold");
        let stored = Some(&s.source);
        assert!(
            stored == self.last_ran.as_ref() || stored == self.landed_start.as_ref(),
            "{stored:?} says running; {:?} ran, and {:?} was being started",
            self.last_ran,
            self.landed_start
        );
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
        assert_eq!(
            self.loaded_list, self.live_list,
            "it scans a program on a list it was not compiled for: {state:?}"
        );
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
                Ask::Save(_) | Ask::DeployMap => {}
            }
            self.names += 1;
            let text = if matches!(ask, Ask::Deploy | Ask::DeployMap) {
                source(self.names)
            } else {
                format!("# map {}\n", self.names)
            };
            if matches!(ask, Ask::DeployMap) {
                self.maps.insert(ticket, format!("# list {}\n", self.names));
            }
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
        // An answer once given never turns into another (a fault after
        // "running" aside, U13), and once gone never comes back.
        for (t, first, gone) in &mut self.given {
            let now = self.seq.answer(*t);
            let same = now == Some(*first)
                || matches!((*first, now), (Answer::Running { .. }, Some(Answer::Faulted)));
            assert!(
                now.is_none() || (!*gone && same),
                "ticket {t} answered again: {first:?}, then {now:?} (gone before: {gone})"
            );
            *gone |= now.is_none();
        }
        let tickets: Vec<Ticket> = self.open.keys().copied().collect();
        for t in tickets {
            let Some(answer) = self.seq.answer(t) else {
                continue;
            };
            let (ask, starts) = self.open.remove(&t).unwrap();
            if self.given.len() == 256 {
                self.given.pop_front();
            }
            self.given.push_back((t, answer, false));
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
                // U13: it faulted before its answer was given.
                (Ask::Run | Ask::Restart | Ask::Deploy, Answer::Faulted) => {
                    assert!(!self.seq.scans(), "answered as faulted and it runs");
                }
                (
                    Ask::Run | Ask::Restart | Ask::Deploy | Ask::DeployMap | Ask::Save(_) | Ask::Update,
                    Answer::NotSaved { stopped_saved },
                ) => {
                    self.updating &= !matches!(ask, Ask::Update);
                    let since = starts != self.starts_asked;
                    assert!(since || !self.seq.scans(), "refused, and it runs");
                    if stopped_saved {
                        assert_eq!(self.found().recorded(), Some(true));
                    }
                }
                (Ask::Run | Ask::Restart | Ask::Deploy | Ask::DeployMap, Answer::Cancelled)
                | (Ask::Deploy | Ask::DeployMap, Answer::DeployRefused)
                | (Ask::Save(_) | Ask::Update | Ask::DeployMap, Answer::Restarting) => {}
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
            What::DeployMap(t) => {
                src.clone_from(&self.texts[&t]);
                map.clone_from(&self.maps[&t]);
            }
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
            self.new_map |= matches!(what, What::Map(_) | What::DeployMap(_));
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

    /// Flash says "stopped" before a planned reset, and before a new
    /// image's slot is selected: the record never says running after a
    /// restart the node made itself.
    fn must_be_recorded(&self, step: Step) {
        let s = self.state();
        let says = self.found().recorded();
        assert_eq!(says, s.recorded, "{step:?} on a record it does not know");
        assert_eq!(says, Some(true), "{step:?}: flash does not say stopped: {s:?}");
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
                let at = self.at_reset;
                let reason = match at {
                    AtReset::Resets => Reason::CoreSw,
                    AtReset::Watchdog => Reason::Watchdog,
                    AtReset::PowerCut => Reason::PowerOn,
                };
                let map_ok = self.map_ok || std::mem::take(&mut self.new_map);
                self.boot(Up {
                    reason,
                    map_ok,
                    ..POWER
                });
                assert!(!self.seq.scans(), "a planned restart started it: {at:?}");
            }
            Step::Fetch(_) => {
                self.must_be_quiet(step);
                assert!(self.updating && !self.fetching);
                self.fetching = true;
            }
            Step::Write { stopped, what } => {
                let unanswered = self.open.values().any(|(ask, _)| matches!(ask, Ask::Stop));
                assert!(stopped || !unanswered, "{step:?} with a Stop not answered");
                // A deploy on a new list is one frame, program and list,
                // never one of them alone, and never "running".
                let asked = |t: &Ticket| self.open.get(t).map(|(ask, _)| *ask);
                match what {
                    What::Map(t) | What::Deploy(t) => {
                        assert_ne!(asked(&t), Some(Ask::DeployMap), "{step:?}: half of it");
                    }
                    What::DeployMap(t) => {
                        assert!(stopped, "{step:?}: a new list recorded as running");
                        let ask = asked(&t);
                        assert!(
                            ask.is_none() || ask == Some(Ask::DeployMap),
                            "{step:?} for {ask:?}"
                        );
                    }
                    What::Stored => {}
                }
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
                        (self.loaded, self.loaded_list) = (None, None);
                        Compiled::Refused { restored: false }
                    }
                    _ => Compiled::Fits,
                };
                if matches!(compiled, Compiled::Fits | Compiled::TooBig) {
                    self.before = self.loaded.replace(self.texts[&t].clone());
                    // A deploy on a new list is compiled against that list
                    // (J0), any other against the one the devices use.
                    let list = self.maps.get(&t).cloned().or_else(|| self.live_list.clone());
                    self.before_list = std::mem::replace(&mut self.loaded_list, list);
                }
                self.seq.done(Done::Compiled(compiled));
            }
            Step::Restore => {
                self.loaded = self.before.take().filter(|_| choice < 230);
                self.loaded_list = self.before_list.take().filter(|_| self.loaded.is_some());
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

    fn reboot(&mut self, up: Up) {
        self.boot(up);
    }

    fn op(&mut self, op: Op) {
        match op {
            Op::Ask(ask) => _ = self.ask(ask),
            Op::Fault => self.fault(),
            Op::Go(flash, choice) => _ = self.go(flash, choice),
            Op::Reboot(up) => self.reboot(up),
            Op::Fetched(ok) => self.fetched(ok),
            Op::NextReset(at) => self.at_reset = at,
            Op::Damage { b, at, up } => {
                let slot = &mut self.slots[usize::from(b)];
                let end = slot.iter().rposition(|x| *x != 0xFF).map_or(SLOT_LEN, |k| k + 1);
                slot[at.index(end)] ^= 0x04;
                let found = self.found();
                self.reboot(up);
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

/// T0, decided: a running program's record says stopped before the reset,
/// in a list save's own frame, or by one more write before new settings.
#[test]
fn a_planned_restart_is_zeros_wait_flag_change_replies_then_reset() {
    for (save, running, want) in [
        (Save::Map, true, "Zero AwaitZeros Write Flush Reset"),
        (Save::Map, false, "Zero AwaitZeros Write Flush Reset"),
        (Save::Other, true, "Zero AwaitZeros Write Change Flush Reset"),
        (Save::Other, false, "Zero AwaitZeros Change Flush Reset"),
    ] {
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
                assert_eq!((what, stopped), (want, true));
            }
            n.begin(step);
            if let Some(step) = n.under_way.take() {
                n.end(step, Flash::Lands, 3);
            }
        }
        assert_eq!(names.join(" "), want, "{save:?}, running {running}");
        assert!(!n.seq.scans(), "{save:?}");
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
                n.reboot(POWER);
                assert!(!n.seq.scans(), "{what}, then a power cut");
            }
        }
    }
}

#[test]
fn a_waiting_request_is_never_overwritten() {
    let mut n = Node::new(Some(true));
    n.ask(Ask::Run).unwrap();
    for ask in STARTS.into_iter().chain(SAVES).chain([Ask::DeployMap]) {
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
                for ask in STARTS.into_iter().chain(SAVES).chain([Ask::DeployMap]) {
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
    n.reboot(POWER);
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
    n.reboot(POWER);
    assert_eq!((n.seq.scans(), n.writes), (false, 1));

    let mut n = Node::new(Some(false));
    n.reboot(Up {
        loads: false,
        ..POWER
    });
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 1));
    n.reboot(POWER);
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
    n.reboot(POWER);
    assert!(!n.seq.scans());
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 2));

    n.slots = good;
    n.slots.iter_mut().for_each(|s| s[60] ^= 1);
    let bad = n.slots.clone();
    n.reboot(POWER);
    n.drain();
    assert_eq!((n.slots == bad, n.writes), (true, 2));
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
}

/// A first save is written twice, whatever it is, and then counts. What a
/// node has saved before costs one. A power-on then finds a good record
/// that says running, and starts nothing (A1).
#[test]
fn a_node_with_no_record_saves_restarts_and_takes_its_first_program() {
    let good_running = |n: &Node| matches!(n.found(), Found::Good(ref s) if !s.stopped);
    let mut n = Node::new(None);
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
    n.ask_now(Ask::Save(Save::Other));
    assert_eq!((n.resets, n.writes), (1, 0));
    n.ask_now(Ask::Save(Save::Map));
    assert_eq!((n.resets, n.writes, n.seq.scans()), (2, 2, false));
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    assert_eq!(n.writes, 3);
    assert!(good_running(&n));
    n.reboot(POWER);
    assert!(!n.seq.scans());
    assert_eq!(says(&n), (Why::UnexpectedRestart, true));

    let mut n = Node::new(None);
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    assert_eq!((n.writes, n.found().recorded()), (2, Some(false)));
    assert!(good_running(&n), "from its first save on");
    n.reboot(POWER);
    assert!(!n.seq.scans());
}

/// A power cut at every step of a node's first deploy, and a Stop: what a
/// boot finds counts (is a good record) only from two whole writes, and
/// the second never says "running" once a Stop is in. The boot itself
/// rewrites a lone record as stopped (the coder list's boot table, column
/// "Doubt": write "stopped", why `doubt`), and that second record makes
/// the pair whole: stopped, never started.
#[test]
fn a_first_deploy_cut_or_stopped_at_any_step_never_starts_by_half() {
    let came_up = |n: &Node, writes: usize, at: &str| {
        assert!(!n.seq.scans(), "{at}");
        match writes {
            0 => assert!(matches!(n.found(), Found::Blank), "{at}: {:?}", n.found()),
            1 => {
                let good = matches!(n.found(), Found::Good(ref s) if s.source == source(1) && s.stopped);
                assert!(
                    good,
                    "{at}: the lone record, rewritten as stopped: {:?}",
                    n.found()
                );
                assert_eq!(says(n), (Why::Doubt, true), "{at}");
            }
            _ => assert_eq!(n.found().recorded(), Some(true), "{at}"),
        }
    };
    for steps in 0..14 {
        let mut n = Node::new(None);
        n.ask(Ask::Deploy).unwrap();
        for _ in 0..steps {
            n.go(Flash::Lands, 3);
        }
        let (writes, under_way) = (n.writes, n.under_way);
        let at = format!("{steps} steps, at {under_way:?}");
        let whole = matches!(n.found(), Found::Good(ref s) if s.source == source(1));
        assert_eq!(whole, writes == 2, "{at}: what a boot finds");
        n.reboot(POWER);
        came_up(&n, writes, &at);
        if writes < 2 {
            assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
        }
    }
    for cut in [Flash::CutErased, Flash::CutAfter] {
        for nth in 1..=2 {
            let mut n = Node::new(None);
            n.ask(Ask::Deploy).unwrap();
            for _ in 1..nth {
                n.until(is_write);
                n.go(Flash::Lands, 3);
            }
            n.until(is_write);
            // The cut, as `go` makes it, with a look at what the boot finds.
            let Some(Step::Write { what, stopped }) = n.under_way.take() else {
                unreachable!()
            };
            n.write(what, stopped, cut);
            let whole = nth == 2 && matches!(cut, Flash::CutAfter);
            let counts = matches!(n.found(), Found::Good(_));
            let at = format!("{cut:?} in write {nth}");
            assert_eq!(counts, whole, "{at}: what a boot finds");
            let landed = nth - 1 + usize::from(matches!(cut, Flash::CutAfter));
            n.reboot(POWER);
            came_up(&n, landed, &at);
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
        n.reboot(POWER);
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
        n.reboot(POWER);
        assert_eq!((says(&n), n.writes), ((Why::Recorded, true), 1));
        assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
        assert!(matches!(n.found(), Found::Good(ref s) if !s.stopped));
        assert_eq!(n.writes, 2);
    }
}

/// A Run or Restart asked while a Stop's save is in doubt (its write could
/// not be read back, and the one made again was reported as failed though
/// it landed) records "running" before the program scans, as every start
/// of the stored program does (the coder list: Run "record 'running'
/// (kept) before Start"), with one write for it and no more. A Stop asked
/// during that write still wins. The harness's scan holds flash to the
/// record; found by `whatever_happens_the_rule_holds`.
#[test]
fn a_start_asked_while_a_stops_save_is_in_doubt_is_recorded_before_it_scans() {
    let in_doubt = |ask: Ask| {
        let mut n = Node::new(None);
        n.ask(Ask::Deploy).unwrap();
        n.until(is_write);
        n.go(Flash::Lands, 3);
        n.ask(Ask::Stop).unwrap();
        n.until(is_write);
        n.go(Flash::Unread(false), 3);
        assert_eq!(n.state().recorded, None);
        n.ask(ask).unwrap();
        n.until(is_write);
        n.go(Flash::FailsButLands, 3);
        assert_eq!(n.found().recorded(), Some(true), "flash says stopped");
        assert_eq!(n.writes, 3);
        n
    };
    for ask in [Ask::Run, Ask::Restart] {
        let mut n = in_doubt(ask);
        n.drain();
        let ran = n.answers.contains(&(ask, Answer::Running { kept: true }));
        assert_eq!(n.seq.scans(), ran, "{ask:?}: {:?}", n.answers);
        if ran {
            assert_eq!(
                n.found().recorded(),
                Some(false),
                "{ask:?}: it runs; flash says stopped"
            );
            assert_eq!(n.writes, 4, "{ask:?}: one write for the start");
        }

        // A Stop asked while that "running" write is under way.
        let mut n = in_doubt(ask);
        let mut running_write = false;
        for _ in 0..50 {
            if matches!(n.under_way, Some(Step::Write { stopped: false, .. })) {
                running_write = true;
                break;
            }
            if !n.go(Flash::Lands, 3) {
                break;
            }
        }
        assert_eq!(running_write, ran, "{ask:?}");
        if running_write {
            n.ask(Ask::Stop).unwrap();
            n.go(Flash::Lands, 3);
            n.drain();
            assert!(!n.seq.scans(), "{ask:?}: the Stop lost: {:?}", n.answers);
            assert_eq!(n.found().recorded(), Some(true), "{ask:?}");
            assert!(
                n.answers.contains(&(Ask::Stop, STOPPED)),
                "{ask:?}: {:?}",
                n.answers
            );
            let started = n
                .answers
                .iter()
                .any(|a| matches!(a, (k, Answer::Running { .. }) if *k == ask));
            assert!(!started, "{ask:?}: answered as running: {:?}", n.answers);
        }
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
            n.reboot(recovery_cut);
            assert!(!n.seq.scans(), "record 2 bad: {a}, it said stopped: {stopped}");
        }
        n.drain();
        n.reboot(POWER);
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
            for ask in STARTS
                .into_iter()
                .chain(SAVES)
                .chain([Ask::Update, Ask::DeployMap])
            {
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
    n.reboot(POWER);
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
        n.reboot(crash);
        assert!(!n.seq.scans(), "{crash:?}");
        assert!(n.loaded.is_some() && n.state().kept, "it is loaded, and shown");
        // Written before the compile: there is nothing left to do.
        assert_eq!((says(&n), n.writes), ((Why::UnexpectedRestart, true), 1));
        assert_eq!(n.seq.poll(), None);
        for up in [POWER, crash, POWER] {
            n.reboot(up);
            n.drain();
            assert_eq!((says(&n), n.writes), ((Why::Recorded, true), 1), "{up:?}");
        }
        // A crash, and a power cut: neither starts it, and the record says
        // so for each.
        for ask in STARTS {
            assert_eq!(n.ask_now(ask), Answer::Running { kept: true });
            assert_eq!(n.seq.stopped(), None);
            n.reboot(crash);
            n.drain();
            assert!(!n.seq.scans(), "{crash:?}, {ask:?}");
            assert_eq!(says(&n), (Why::UnexpectedRestart, true));
            assert_eq!(n.ask_now(ask), Answer::Running { kept: true });
            n.reboot(POWER);
            assert!(!n.seq.scans(), "a running machine, and a power cut");
            assert_eq!(says(&n), (Why::UnexpectedRestart, true));
        }
    }
}

/// After a crash "stopped" is written. Until one lands the node says it is
/// not saved; the next boot writes it, and nothing starts meanwhile.
#[test]
fn a_crash_is_written_down_and_says_so_until_it_is() {
    let untouched = Up {
        early: Flash::Untouched,
        ..PANIC
    };
    for crashes in 1..4 {
        let mut n = Node::new(Some(false));
        for _ in 0..crashes {
            n.reboot(untouched);
        }
        assert_eq!(says(&n), (Why::UnexpectedRestart, false));
        // It is tried again, before anything else.
        n.until(is_write);
        n.go(Flash::Untouched, 3);
        n.drain();
        assert_eq!(says(&n), (Why::UnexpectedRestart, false));
        n.reboot(POWER);
        assert!(!n.seq.scans(), "{crashes} crashes");
        assert_eq!(says(&n), (Why::UnexpectedRestart, true), "written at this boot");
    }
    // Once the write got as far as the erase, wherever it stopped, the
    // record never says running again.
    for early in [
        Flash::CutErased,
        Flash::CutAfter,
        Flash::FailsButLands,
        Flash::Unread(true),
        Flash::Unread(false),
    ] {
        let mut n = Node::new(Some(false));
        n.reboot(Up { early, ..PANIC });
        assert_ne!(n.found().recorded(), Some(false), "{early:?}");
        n.reboot(POWER);
        assert!(!n.seq.scans(), "{early:?}");
    }
    let mut frame = vec![0xFF; SLOT_LEN];
    let len = encode("p", &source(0), "# map\n", true, 3, &mut frame).unwrap();
    for part in 0..=len {
        let mut n = Node::new(Some(false));
        n.slots[0].fill(0xFF);
        n.slots[0][..part].copy_from_slice(&frame[..part]);
        assert_ne!(n.found().recorded(), Some(false), "{part} of {len} bytes");
        n.boot(POWER);
        assert!(!n.seq.scans(), "{part} of {len} bytes");
    }
    // A planned restart writes it first.
    for save in SAVES.into_iter().chain([Ask::Update]) {
        let mut n = Node::new(Some(false));
        n.reboot(untouched);
        n.until(is_write);
        n.go(Flash::Untouched, 3);
        n.drain();
        n.ask(save).unwrap();
        n.drain();
        assert_eq!((n.resets, n.seq.scans()), (1, false), "{save:?}");
        assert_eq!(n.found().recorded(), Some(true), "{save:?}");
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
        n.reboot(Up { compiles, ..POWER });
        assert!(!n.seq.scans(), "{compiles:?}");
        assert_eq!((n.state().recorded, n.writes), (Some(true), 1), "{compiles:?}");
        assert!(says(&n).1);
        n.reboot(POWER);
        assert!(!n.seq.scans(), "{compiles:?}");
    }
    // Power cuts in the compile, and no crash: a boot that starts nothing,
    // written once.
    let mut n = Node::new(Some(false));
    let compiles = [power, power, power];
    n.reboot(Up { compiles, ..POWER });
    assert_eq!((n.seq.scans(), n.writes), (false, 1));
}

/// A Run right after a crash waits for "stopped" to be tried first, when
/// the write before the compile had failed.
#[test]
fn the_crash_is_written_down_before_anything_starts() {
    let mut n = Node::new(Some(false));
    let early = Flash::Untouched;
    n.reboot(Up { early, ..PANIC });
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
        n.reboot(bad);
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

        // A deploy that brings its own list is taken on an unusable one,
        // and leaves the node stopped on it.
        let mut n = Node::new(record);
        n.reboot(bad);
        n.drain();
        assert_eq!(n.ask_now(Ask::DeployMap), Answer::Restarting, "{record:?}");
        assert!(!n.seq.scans());
        assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
    }
}

/// T0, decided 2026-11-30: a restart the node plans never starts the
/// program, however the reset goes, and leaves "stopped" on flash, so that
/// the record never says running after it. Run starts it again.
#[test]
fn a_planned_restart_never_starts_the_program() {
    for save in SAVES {
        for at in [AtReset::Resets, AtReset::PowerCut, AtReset::Watchdog] {
            let mut n = Node::new(Some(false));
            n.at_reset = at;
            n.ask(save).unwrap();
            names_to_reset(&mut n);
            assert!(!n.seq.scans(), "{save:?}, {at:?}");
            assert_eq!(says(&n), (Why::Recorded, true), "{save:?}, {at:?}");
            assert_eq!(n.found().recorded(), Some(true), "{save:?}, {at:?}");
            for up in [POWER, PANIC, POWER] {
                n.reboot(up);
                assert!(!n.seq.scans(), "{save:?}, {at:?}, then {up:?}");
            }
            assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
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
    n.reboot(PANIC);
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
        n.reboot(up);
        n.drain();
        assert_eq!(says(&n), (why, true), "it is written down");
        n.reboot(POWER);
        assert!(!n.seq.scans(), "it is right again, and nobody pressed Run");
    }
    // It was running, and the power went: nothing starts it at the boot.
    let mut n = Node::new(Some(false));
    n.reboot(POWER);
    assert_eq!(says(&n), (Why::UnexpectedRestart, true));
    assert_eq!(says(&Node::new(None)), (Why::NoProgram, true));
    let mut n = Node::new(Some(false));
    n.slots[1][0] ^= 0xFF;
    for up in [POWER, PANIC] {
        n.reboot(up);
        n.drain();
        assert_eq!(says(&n), (Why::Doubt, true), "{up:?}: written down");
        n.slots[1][0] ^= 0xFF;
    }
}

/// Some place in a frame, for a write torn there.
fn some_index() -> Index {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    any::<Index>()
        .new_tree(&mut TestRunner::deterministic())
        .unwrap()
        .current()
}

/// The program and the I/O list that are stored now.
fn pair(n: &Node) -> Option<(String, String)> {
    choose(&n.slots[0], &n.slots[1]).map(|s| (s.source, s.map))
}

/// J0 (decided 2026-11-30): a deploy on a new I/O list is one request.
/// The program is compiled first; then the outputs are zeroed and waited
/// for, program and list go to flash in one frame recorded as stopped, the
/// answer goes out, and the node restarts. It comes back with both loaded
/// and stopped until Run, whatever ran before.
#[test]
fn a_deploy_on_a_new_list_is_one_frame_and_comes_back_stopped() {
    for record in [Some(false), Some(true)] {
        let mut n = Node::new(record);
        let t = n.ask(Ask::DeployMap).unwrap();
        let mut names = Vec::new();
        let mut writes = Vec::new();
        while n.resets == 0 {
            let step = n.seq.poll().expect("a reset ends it");
            names.push(format!("{step:?}").split([' ', '(']).next().unwrap().to_string());
            if let Step::Write { what, stopped } = step {
                writes.push((what, stopped));
            }
            n.begin(step);
            if let Some(step) = n.under_way.take() {
                n.end(step, Flash::Lands, 3);
            }
            n.collect();
            assert!(names.len() < 40, "{names:?}");
        }
        let what = format!("{record:?}");
        let compiled = names.iter().position(|s| s == "Compile");
        let zeroed = names.iter().position(|s| s == "Zero");
        assert!(
            compiled.is_some() && compiled < zeroed,
            "{what}: compiled first: {names:?}"
        );
        assert_eq!(writes, [(What::DeployMap(t), true)], "{what}: one frame");
        assert_eq!(names.last().map(String::as_str), Some("Reset"), "{what}");
        assert_eq!(n.answers, [(Ask::DeployMap, Answer::Restarting)], "{what}");
        let want = (source(n.names), format!("# list {}\n", n.names));
        assert_eq!(pair(&n), Some(want.clone()), "{what}");
        assert_eq!(n.loaded.as_ref(), Some(&want.0), "{what}: loaded");
        assert!(!n.seq.scans(), "{what}");
        assert_eq!(says(&n), (Why::Recorded, true), "{what}");
        for up in [POWER, PANIC, POWER] {
            n.reboot(up);
            assert!(!n.seq.scans(), "{what}, then {up:?}");
        }
        assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true }, "{what}");
        assert_eq!(n.loaded.as_ref(), Some(&want.0));
    }
    // A node's first record is written twice (T1), and both are the frame.
    let mut n = Node::new(None);
    assert_eq!(n.ask_now(Ask::DeployMap), Answer::Restarting);
    assert_eq!((n.writes, n.resets, n.seq.scans()), (2, 1, false));
    assert!(matches!(n.found(), Found::Good(ref s) if s.stopped && s.map == "# list 1\n"));
}

/// A program that does not compile, or does not fit one frame with its
/// list, changes nothing: nothing is written, the node does not restart,
/// and the list and the program before it are still the stored ones.
#[test]
fn a_refused_program_on_a_new_list_changes_nothing() {
    for record in [Some(false), Some(true), None] {
        // Refused and put back; too big; refused, and what ran before
        // could not be loaded again (recorded as a stop, as for any
        // deploy: that write keeps the stored program and list).
        for choice in [1u8, 0, 202] {
            let mut n = Node::new(record);
            let (before, ran) = (pair(&n), n.loaded.clone());
            n.ask(Ask::DeployMap).unwrap();
            n.until(|s| matches!(s, Step::Compile(_)));
            n.go(Flash::Lands, choice);
            n.drain();
            let what = format!("{record:?}, compile {choice}");
            assert_eq!(n.resets, 0, "{what}");
            if choice != 202 {
                assert_eq!(n.writes, 0, "{what}");
            }
            assert_eq!(pair(&n), before, "{what}: the stored pair");
            let answer = n
                .answers
                .iter()
                .find(|(ask, _)| *ask == Ask::DeployMap)
                .map(|(_, a)| *a);
            let refused = matches!(answer, Some(Answer::DeployRefused | Answer::NotSaved { .. }));
            assert!(refused, "{what}: {answer:?}");
            if choice != 202 {
                assert_eq!(n.loaded, ran, "{what}: the program before is back");
            }
            n.reboot(POWER);
            assert_eq!(pair(&n), before, "{what}");
        }
    }
}

/// A Stop, a crash or a power cut at any step of a deploy on a new list, or
/// a frame that does not land whole: the node holds the old program with
/// the old list, or the new one with the new list, never one with the
/// other's, and never runs the new one before someone presses Run.
#[test]
fn a_deploy_on_a_new_list_cut_off_anywhere_leaves_one_whole_pair() {
    #[derive(Debug, Clone, Copy)]
    enum Cut {
        Stop,
        Reboot(Up),
        Write(Flash),
    }
    let cuts = [
        Cut::Stop,
        Cut::Reboot(POWER),
        Cut::Reboot(PANIC),
        Cut::Write(Flash::CutErased),
        Cut::Write(Flash::CutAfter),
        Cut::Write(Flash::Torn(some_index())),
        Cut::Write(Flash::FailsButLands),
        Cut::Write(Flash::Untouched),
        Cut::Write(Flash::Unread(true)),
        Cut::Write(Flash::Unread(false)),
    ];
    for record in [Some(false), Some(true)] {
        for cut in cuts {
            for steps in 0..10 {
                let mut n = Node::new(record);
                let old = pair(&n).expect("a stored pair");
                let t = n.ask(Ask::DeployMap).unwrap();
                let new = (n.texts[&t].clone(), n.maps[&t].clone());
                for _ in 0..steps {
                    if n.resets > 0 || n.under_way.is_some_and(is_write) {
                        break;
                    }
                    n.go(Flash::Lands, 3);
                }
                if n.resets > 0 {
                    break;
                }
                let what = format!("{record:?}, {cut:?} after {steps} steps");
                match cut {
                    Cut::Stop => _ = n.ask(Ask::Stop).unwrap(),
                    Cut::Reboot(up) => n.reboot(up),
                    Cut::Write(flash) => {
                        if !n.under_way.is_some_and(is_write) {
                            continue;
                        }
                        // Reported as failed and on flash whole: whether it
                        // goes on is not pinned.
                        let ok = matches!(flash, Flash::CutAfter | Flash::FailsButLands);
                        n.go(flash, 3);
                        if !ok && !flash.cuts() {
                            n.drain();
                            assert_eq!(n.resets, 0, "{what}: restarted on a failed write");
                            assert!(!n.seq.scans(), "{what}");
                        }
                    }
                }
                n.drain();
                if matches!(cut, Cut::Stop) {
                    assert!(n.answers.contains(&(Ask::Stop, STOPPED)), "{what}");
                    assert!(!n.seq.scans(), "{what}");
                }
                let now = pair(&n);
                assert!(
                    now == Some(old.clone()) || now == Some(new.clone()),
                    "{what}: {now:?}"
                );
                n.reboot(POWER);
                let ran_new = n.seq.scans() && n.loaded.as_ref() == Some(&new.0);
                assert!(!ran_new, "{what}: the new program started at a boot");
                if pair(&n) == Some(new.clone()) {
                    assert!(!n.seq.scans(), "{what}");
                }
            }
        }
    }
}

/// U13: a program that faults before its start is answered is never
/// answered as running. Its fault is recorded as a stop; a deployed one
/// stays the stored program.
#[test]
fn a_start_that_faults_before_its_answer_is_not_answered_as_running() {
    for ask in STARTS {
        let mut n = Node::new(Some(true));
        n.ask(ask).unwrap();
        // Step without reading answers, until it scans: its first scan.
        for _ in 0..40 {
            if n.seq.scans() {
                break;
            }
            let step = n.seq.poll().expect("it starts");
            n.begin(step);
            if let Some(step) = n.under_way.take() {
                n.end(step, Flash::Lands, 3);
            }
        }
        assert!(n.seq.scans(), "{ask:?} started");
        n.fault();
        n.drain();
        let answer = n.answers.iter().find(|(a, _)| *a == ask).map(|(_, a)| *a);
        assert_eq!(answer, Some(Answer::Faulted), "{ask:?}");
        assert_eq!(says(&n), (Why::Fault, true), "{ask:?}");
        assert_eq!(n.found().recorded(), Some(true), "{ask:?}");
        if ask == Ask::Deploy {
            assert_eq!(n.stored(), n.loaded, "the deployed program is kept");
        }
        n.reboot(POWER);
        assert!(!n.seq.scans(), "{ask:?}");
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
        1 => Just(Ask::DeployMap),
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
    /// no boot starts anything (A1); a record a boot finds that says
    /// running is never one after a stop said to be saved or a crash
    /// written down, and holds only what ran or was being started; a Stop
    /// zeroes at once, and nothing is written or reset before the zeros
    /// were waited for; a restart the node plans has "stopped" on flash
    /// first; a deploy on a new list is one frame, never "running". Nothing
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
        n.reboot(POWER);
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
        n.reboot(POWER);
        prop_assert!(!loaded || !n.seq.scans());
    }
}

/// A node whose two slots both fail their check (`Found::Bad`).
fn on_bad_slots() -> Node {
    let mut n = Node::new(Some(true));
    n.slots.iter_mut().for_each(|s| s[60] ^= 1);
    n.reboot(POWER);
    n.drain();
    assert!(matches!(n.found(), Found::Bad), "{:?}", n.found());
    n
}

/// Two unreadable slots are never written over from nothing: the coder
/// list's boot table, column "Bad": "nothing loaded, no write"; v2's
/// accepted choice: "two bad slots are not written at boot and count as
/// unknown, not as 'no record'". What is on them may be read yet, and a
/// frame made up from nothing would put an empty program and list in
/// their place. A Stop on such a node still zeroes at once (the harness
/// checks that in `ask`) and is answered, saying it is not saved.
#[test]
fn a_stop_on_two_unreadable_slots_writes_nothing_over_them() {
    let mut n = on_bad_slots();
    let (bad, writes) = (n.slots.clone(), n.writes);
    let answer = n.ask_now(Ask::Stop);
    assert_eq!(
        n.writes - writes,
        0,
        "{answer:?}: a write over two unreadable slots"
    );
    assert!(
        n.slots == bad,
        "{answer:?}: the unreadable slots were written over"
    );
    assert_eq!(answer, Answer::Stopped { saved: false });
    assert!(!n.seq.scans());
}

/// The same for a settings save (`Save::Other`): no flag is written over
/// two unreadable slots, and, the record being unknown, no restart is
/// planned either (v2 decision 3: "None blocks a planned restart and any
/// start until a write succeeds"; U1: `may_restart` only when flash says
/// stopped). The save is answered, and not with "restarting".
#[test]
fn a_settings_save_on_two_unreadable_slots_writes_no_flag_over_them() {
    let mut n = on_bad_slots();
    let (bad, writes, resets) = (n.slots.clone(), n.writes, n.resets);
    let answer = n.ask_now(Ask::Save(Save::Other));
    assert_eq!(
        n.writes - writes,
        0,
        "{answer:?}: a write over two unreadable slots"
    );
    assert!(
        n.slots == bad,
        "{answer:?}: the unreadable slots were written over"
    );
    assert_eq!(
        n.resets, resets,
        "{answer:?}: a planned restart on an unknown record"
    );
    assert_ne!(answer, Answer::Restarting);
}

/// Every request is answered through a ticket, and a node runs for months:
/// what the sequence keeps for answers must stay bounded, or a few
/// thousand requests since boot exhaust a board's heap. Twenty thousand
/// requests, each brought to rest, with their answers read as the
/// firmware does (and, in the second run, never read, as when a client
/// goes away): the first hundred tickets' answers are gone, and the last
/// four's (one per connection a board serves at once) can still be read,
/// and read again (a start's reply is read once more after its first
/// scan). Time reaches the sequence only through `ask`, a minute apart
/// here, so a window by time or by count passes alike.
#[test]
fn answers_are_kept_for_the_last_few_requests_and_not_for_ever() {
    fn settle(seq: &mut Sequence) {
        for _ in 0..20 {
            match seq.poll() {
                None => return,
                Some(Step::AwaitZeros) => seq.done(Done::Zeros),
                Some(Step::Write { stopped, .. }) => seq.done(Done::Wrote(OnFlash {
                    ok: true,
                    recorded: Some(stopped),
                    kept: true,
                })),
                Some(Step::Zero | Step::Start { .. }) => {}
                Some(other) => panic!("{other:?} for a Run or a Stop"),
            }
        }
        panic!("it never came to rest");
    }
    for read in [true, false] {
        let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
        encode("p", &source(0), "# map\n", true, 1, &mut slots[0]).unwrap();
        encode("p", &source(0), "# map\n", true, 2, &mut slots[1]).unwrap();
        let boot = Boot {
            loads: true,
            map_ok: true,
            cause: Cause::PowerOn,
            was_running: Some(false),
        };
        let mut seq = Sequence::boot(&select(&slots[0], &slots[1]), boot);
        let (mut tickets, mut now_ms) = (Vec::new(), 0);
        for _ in 0..10_000 {
            for ask in [Ask::Run, Ask::Stop] {
                now_ms += START_EVERY_MS;
                let t = seq.ask(ask, now_ms).unwrap_or_else(|e| panic!("{ask:?}: {e:?}"));
                settle(&mut seq);
                if read {
                    assert!(seq.answer(t).is_some(), "{ask:?} {t} at rest and not answered");
                }
                tickets.push(t);
            }
        }
        let old = tickets[..100]
            .iter()
            .filter(|t| seq.answer(**t).is_some())
            .count();
        assert_eq!(old, 0, "read {read}: answers kept for requests 20 000 back");
        for t in &tickets[tickets.len() - 4..] {
            assert!(
                seq.answer(*t).is_some(),
                "read {read}: a recent answer {t} is gone"
            );
            assert!(seq.answer(*t).is_some(), "read {read}: {t} cannot be read twice");
        }
    }
}

/// A deploy on a new list whose frame is reported as not written though
/// all of it landed, or landed and could not be read back (U14): the
/// program a node scans is always the one compiled for the list its
/// devices were made from (J0: one frame, program and list; "a failed
/// frame write: `NotSaved`, no reset"; v2's accepted choice "write failed,
/// the old one is restored"). The harness holds every scan to that pair;
/// Run and Restart are pressed after it, and again after a power cut.
#[test]
fn a_new_list_frame_that_fails_but_lands_never_scans_a_program_on_another_list() {
    for record in [Some(false), Some(true)] {
        for flash in [Flash::FailsButLands, Flash::Unread(true)] {
            let mut n = Node::new(record);
            n.ask(Ask::DeployMap).unwrap();
            n.until(|s| {
                matches!(
                    s,
                    Step::Write {
                        what: What::DeployMap(_),
                        ..
                    }
                )
            });
            n.go(flash, 3);
            n.drain();
            let what = format!("{record:?}, {flash:?}: {:?}", n.answers);
            assert!(
                matches!(n.answers.last(), Some((Ask::DeployMap, Answer::NotSaved { .. }))),
                "{what}"
            );
            assert_eq!(n.resets, 0, "{what}");
            for ask in [Ask::Run, Ask::Restart, Ask::Stop, Ask::Run] {
                if n.ask(ask).is_ok() {
                    n.drain();
                }
            }
            n.reboot(POWER);
            if n.ask(Ask::Run).is_ok() {
                n.drain();
            }
        }
    }
}

/// A deploy brings a program to a node whose slots both failed their
/// check, and its own frame, read back, makes them readable again: from
/// then on a Stop is saved and a settings save restarts, as on any node
/// (`Sequence::unreadable`, 2026-12-12: "until a deploy writes a program
/// again").
#[test]
fn unreadable_slots_a_deploy_wrote_over_take_stops_and_saves_again() {
    let mut n = on_bad_slots();
    assert!(n.seq.unreadable());
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    assert!(!n.seq.unreadable(), "{:?}", n.found());
    let writes = n.writes;
    assert_eq!(n.ask_now(Ask::Stop), STOPPED);
    assert_eq!(n.writes - writes, 1, "the Stop is written down");
    let resets = n.resets;
    assert_eq!(n.ask_now(Ask::Save(Save::Other)), Answer::Restarting);
    assert_eq!(n.resets - resets, 1);
}

/// A deploy whose own frame fails over unreadable slots (not written, or
/// not read back) has not made them readable: a Stop and a settings save
/// after it still write nothing over them and restart nothing.
#[test]
fn a_deploy_that_fails_over_unreadable_slots_leaves_them_unwritten_by_others() {
    for flash in [Flash::Untouched, Flash::Unread(false)] {
        let mut n = on_bad_slots();
        n.ask(Ask::Deploy).unwrap();
        n.until(is_write);
        n.go(flash, 3);
        n.drain();
        let what = format!("{flash:?}: {:?}", n.answers);
        assert!(!n.seq.scans(), "{what}");
        assert!(n.seq.unreadable(), "{what}: {:?}", n.found());
        let (slots, writes, resets) = (n.slots.clone(), n.writes, n.resets);
        let stop = n.ask_now(Ask::Stop);
        let save = n.ask_now(Ask::Save(Save::Other));
        let what = format!("{what}, then {stop:?}, {save:?}");
        assert_eq!(n.writes - writes, 0, "{what}");
        assert!(n.slots == slots, "{what}");
        assert_eq!(
            (n.resets - resets, stop),
            (0, Answer::Stopped { saved: false }),
            "{what}"
        );
        assert_ne!(save, Answer::Restarting, "{what}");
    }
}

/// An update asked on unreadable slots is not done: the new image is not
/// selected (that needs flash to say stopped, which it cannot), nothing is
/// written over the slots, nothing restarts, and the answer says it was
/// not done and the stop is not saved.
#[test]
fn an_update_on_unreadable_slots_is_not_done_and_writes_nothing() {
    let mut n = on_bad_slots();
    let (bad, writes) = (n.slots.clone(), n.writes);
    let answer = n.ask_now(Ask::Update);
    assert!(
        matches!(
            answer,
            Answer::NotSaved { stopped_saved: false } | Answer::UpdateFailed
        ),
        "{answer:?}"
    );
    assert_eq!((n.writes - writes, n.resets), (0, 0), "{answer:?}");
    assert!(n.slots == bad, "{answer:?}");
    assert!(!n.updating, "{answer:?}: the update never ended");
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
}

/// A Stop asked while a settings save on unreadable slots waits for its
/// zeros: both are answered, neither writes over the slots, nothing
/// restarts, and the Stop says it is not saved.
#[test]
fn a_stop_during_a_settings_save_on_unreadable_slots_writes_nothing() {
    let mut n = on_bad_slots();
    let (bad, writes) = (n.slots.clone(), n.writes);
    n.ask(Ask::Save(Save::Other)).unwrap();
    n.until(|s| matches!(s, Step::AwaitZeros));
    n.ask(Ask::Stop).unwrap();
    n.drain();
    let what = format!("{:?}", n.answers);
    assert_eq!((n.writes - writes, n.resets), (0, 0), "{what}");
    assert!(n.slots == bad, "{what}");
    assert!(
        n.answers.contains(&(Ask::Stop, Answer::Stopped { saved: false })),
        "{what}"
    );
    let save = n.answers.iter().find(|(a, _)| *a == Ask::Save(Save::Other));
    assert!(save.is_some_and(|(_, a)| *a != Answer::Restarting), "{what}");
    assert!(n.seq.unreadable());
}

/// The longest a reply waits for its answer (`ANSWER_KEEP_MS`'s doc: a
/// start's reply 5 s, then 500 ms for its first scan; a deploy's 5 s).
const LONGEST_WAIT_MS: u64 = 5_500;

/// The answer of a request is readable for as long as its reply can wait
/// for it, however many Stops come after it in that time. Stops are never
/// refused or queued; a Stop's reply polls every 10 ms, so four
/// connections ask at most about 400 a second. Here they come one a
/// millisecond, faster than that, for the whole of the longest wait. A
/// Run is asked and a Stop cancels it; the Run's answer is still there at
/// the end. The burst comes from the contract, not from how many answers
/// the node keeps.
#[test]
fn an_answer_not_yet_read_outlives_a_burst_of_stops_after_it() {
    let mut n = Node::new(Some(true));
    let run = n.ask(Ask::Run).unwrap();
    n.ask(Ask::Stop).unwrap();
    n.drain();
    let first = n.seq.answer(run);
    assert_eq!(first, Some(Answer::Cancelled), "{:?}", n.answers);
    let asked_at = n.now_ms;
    while n.now_ms - asked_at < LONGEST_WAIT_MS {
        n.ask(Ask::Stop).unwrap();
        n.drain();
    }
    assert_eq!(
        n.seq.answer(run),
        first,
        "the Run's answer was dropped before its reply read it"
    );
}

/// Brings a sequence to rest with every step working.
fn settle(seq: &mut Sequence) {
    for _ in 0..20 {
        match seq.poll() {
            None => return,
            Some(Step::AwaitZeros) => seq.done(Done::Zeros),
            Some(Step::Write { stopped, .. }) => seq.done(Done::Wrote(OnFlash {
                ok: true,
                recorded: Some(stopped),
                kept: true,
            })),
            Some(Step::Zero | Step::Start { .. }) => {}
            Some(other) => panic!("{other:?} for a Run or a Stop"),
        }
    }
    panic!("it never came to rest");
}

/// The wear budget holds over any stretch of time, also once more starts
/// have been made than answers are kept: in any span of T ms there are
/// never more than `START_BURST + T / START_EVERY_MS + 1` starts that
/// write. Twenty thousand Run and Stop pairs, at gaps from a millisecond
/// to half an hour, from a fixed seed.
#[test]
fn the_start_budget_holds_over_any_span_however_many_starts_came_before() {
    let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
    encode("p", &source(0), "# map\n", true, 1, &mut slots[0]).unwrap();
    encode("p", &source(0), "# map\n", true, 2, &mut slots[1]).unwrap();
    let boot = Boot {
        loads: true,
        map_ok: true,
        cause: Cause::PowerOn,
        was_running: Some(false),
    };
    let mut seq = Sequence::boot(&select(&slots[0], &slots[1]), boot);
    let (mut seed, mut now_ms, mut started) = (0x2545_F491_4F6C_DD1D_u64, 0u64, Vec::new());
    for _ in 0..20_000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        now_ms += match seed % 10 {
            0..=5 => 1 + seed % 5,
            6..=8 => 1_000 + seed % START_EVERY_MS,
            _ => seed % (30 * START_EVERY_MS),
        };
        if seq.ask(Ask::Run, now_ms).is_ok() {
            started.push(now_ms);
        }
        settle(&mut seq);
        seq.ask(Ask::Stop, now_ms).unwrap();
        settle(&mut seq);
    }
    assert!(
        started.len() > 100,
        "too few starts to say anything: {}",
        started.len()
    );
    for (i, from) in started.iter().enumerate() {
        for (k, to) in started[i..].iter().enumerate() {
            let allowed = u64::from(START_BURST) + (to - from) / START_EVERY_MS + 1;
            assert!(
                (k as u64) < allowed,
                "{} starts from {from} ms to {to} ms, {allowed} allowed",
                k + 1
            );
        }
    }
}

/// A sequence booted on a good record that says stopped, its program
/// loaded.
fn stopped_sequence() -> Sequence {
    let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
    encode("p", &source(0), "# map\n", true, 1, &mut slots[0]).unwrap();
    encode("p", &source(0), "# map\n", true, 2, &mut slots[1]).unwrap();
    let boot = Boot {
        loads: true,
        map_ok: true,
        cause: Cause::PowerOn,
        was_running: Some(false),
    };
    Sequence::boot(&select(&slots[0], &slots[1]), boot)
}

/// Brings a sequence to rest, every step working, and reads no answer.
/// True: it came to a planned reset.
fn rest(seq: &mut Sequence) -> bool {
    for _ in 0..40 {
        match seq.poll() {
            None => return false,
            Some(Step::Reset) => return true,
            Some(Step::Zero | Step::Start { .. }) => {}
            Some(Step::AwaitZeros) => seq.done(Done::Zeros),
            Some(Step::Write { stopped, .. }) => seq.done(Done::Wrote(OnFlash {
                ok: true,
                recorded: Some(stopped),
                kept: true,
            })),
            Some(Step::Compile(_)) => seq.done(Done::Compiled(Compiled::Fits)),
            Some(Step::Restore) => seq.done(Done::Restored {
                loaded: true,
                kept: true,
            }),
            Some(Step::Change(_)) => seq.done(Done::Changed(true)),
            Some(Step::Flush) => seq.done(Done::Flushed),
            Some(step @ Step::Fetch(_)) => panic!("{step:?}"),
        }
    }
    panic!("it never came to rest");
}

/// Stops one a millisecond for `for_ms`, each brought to rest and its
/// answer read, as a Stop's reply does.
fn stops_for(seq: &mut Sequence, now_ms: &mut u64, for_ms: u64) {
    let from = *now_ms;
    while *now_ms - from < for_ms {
        *now_ms += 1;
        let t = seq.ask(Ask::Stop, *now_ms).unwrap();
        rest(seq);
        assert!(seq.answer(t).is_some(), "a Stop at rest with no answer");
    }
}

/// U13 over the new answer log: a Run whose program faults on its first
/// scan is answered as faulted, also when Stops flood in during the 500 ms
/// its reply waits for that scan, and whether or not the reply read its
/// answer once before.
#[test]
fn a_starts_fault_verdict_outlives_a_burst_of_stops_in_its_first_scan_wait() {
    for read_first in [true, false] {
        let mut seq = stopped_sequence();
        let mut now_ms = 1;
        let run = seq.ask(Ask::Run, now_ms).unwrap();
        rest(&mut seq);
        if read_first {
            assert_eq!(seq.answer(run), Some(Answer::Running { kept: true }));
        }
        seq.fault();
        stops_for(&mut seq, &mut now_ms, 500);
        assert_eq!(seq.answer(run), Some(Answer::Faulted), "read first: {read_first}");
    }
}

/// A deploy's reply waits up to 5 s for its answer and reads it once. An
/// answer nobody has read yet (the deploy ran, or a Stop cancelled it
/// while it compiled) is still there after Stops one a millisecond for the
/// whole of that wait.
#[test]
fn an_unread_deploy_answer_outlives_a_burst_of_stops_for_its_whole_wait() {
    let cases = [(Ask::Deploy, false), (Ask::Deploy, true), (Ask::DeployMap, true)];
    for (ask, cancelled) in cases {
        let mut seq = stopped_sequence();
        let mut now_ms = 1;
        let t = seq.ask(ask, now_ms).unwrap();
        if cancelled {
            for _ in 0..10 {
                match seq.poll() {
                    Some(Step::Compile(_)) => break,
                    Some(Step::Zero) => {}
                    Some(Step::AwaitZeros) => seq.done(Done::Zeros),
                    other => panic!("{ask:?}: {other:?} before its compile"),
                }
            }
            now_ms += 1;
            seq.ask(Ask::Stop, now_ms).unwrap();
            seq.done(Done::Compiled(Compiled::Fits));
        }
        assert!(!rest(&mut seq), "{ask:?} restarted");
        stops_for(&mut seq, &mut now_ms, 5_000);
        let got = seq.answer(t);
        let what = format!("{ask:?}, cancelled {cancelled}: {got:?}");
        if cancelled {
            assert_eq!(got, Some(Answer::Cancelled), "{what}");
        } else {
            assert!(matches!(got, Some(Answer::Running { .. })), "{what}");
        }
    }
}

/// A settings save is answered once. Its answer may be gone from the log
/// before its restart (here it is given at the Flush, and Stops asked well
/// past every reply's wait come in after it); it is never given again,
/// nor another, and the restart still happens.
#[test]
fn a_settings_save_is_answered_once_even_once_its_answer_is_gone() {
    let mut seq = stopped_sequence();
    let save = seq.ask(Ask::Save(Save::Other), 1).unwrap();
    for _ in 0..10 {
        match seq.poll() {
            Some(Step::Flush) => break,
            Some(Step::Zero) => {}
            Some(Step::AwaitZeros) => seq.done(Done::Zeros),
            Some(Step::Change(_)) => seq.done(Done::Changed(true)),
            other => panic!("{other:?} before its Flush"),
        }
    }
    assert_eq!(seq.answer(save), Some(Answer::Restarting));
    // Stops, long after; they wait for the Flush, then are answered.
    let mut now_ms = 2 + ANSWER_KEEP_MS;
    let mut stops = Vec::new();
    for _ in 0..1_000 {
        now_ms += 1;
        stops.push(seq.ask(Ask::Stop, now_ms).unwrap());
    }
    seq.done(Done::Flushed);
    let mut reset = false;
    let mut gone = false;
    for _ in 0..40 {
        let step = seq.poll();
        let got = seq.answer(save);
        gone |= got.is_none();
        assert!(
            got.is_none() || (!gone && got == Some(Answer::Restarting)),
            "the save answered again: {got:?} at {step:?}"
        );
        match step {
            None => break,
            Some(Step::Reset) => {
                reset = true;
                break;
            }
            Some(Step::Zero) => {}
            Some(Step::AwaitZeros) => seq.done(Done::Zeros),
            Some(Step::Write { stopped, .. }) => seq.done(Done::Wrote(OnFlash {
                ok: true,
                recorded: Some(stopped),
                kept: true,
            })),
            other => panic!("{other:?} after the save's Flush"),
        }
    }
    assert!(
        gone,
        "nothing pushed the save's answer out: the test proves nothing"
    );
    assert!(reset, "the save never restarted");
    assert!(
        seq.answer(*stops.last().unwrap()).is_some(),
        "the last Stop was not answered"
    );
}
