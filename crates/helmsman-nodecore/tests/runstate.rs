//! When a node may start its program (card `map-save-restart`): a machine
//! an engineer stopped must not start because the node restarted itself.
//! `helmsman_nodecore::runstate` holds the rules, pure, for both firmwares
//! and the host stand-in.
//!
//! How a caller uses `next`, which [`Node`] below follows over real frames
//! in two slots with power cuts and failed writes at every write:
//!
//! - The state `next` returns is the one that holds ONCE ITS WRITE IS ON
//!   FLASH. Its `recorded` is the flag of every frame written for the
//!   event, also when `next` asked for none (a map save always writes).
//! - A write takes time and a Stop does not wait for it. So after a write
//!   only `recorded` is taken over, into the state as it is by then; a
//!   Run, Restart or deploy that a Stop arrived behind does not start.
//! - A write that fails may still have reached flash: `recorded` is read
//!   back from flash, and what asked for the write does not happen.
//! - The node may restart itself only when `next(now, SelfRestart)` asks
//!   for no write, `now` being the state at that instant.
//! - At boot both fields are the record's flag, false with no record.

use helmsman_nodecore::program::{self, SLOT_LEN, Stored, choose, encode};
use helmsman_nodecore::runstate::{Event, RunState, next, starts_at_boot};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;
use proptest::sample::Index;

const EVENTS: [Event; 6] = [
    Event::Run,
    Event::Stop,
    Event::Restart,
    Event::DeployAccepted,
    Event::DeployRefused,
    Event::SelfRestart,
];

const fn rs(stopped: bool, recorded: bool) -> RunState {
    RunState { stopped, recorded }
}

const STATES: [RunState; 4] = [rs(false, false), rs(true, false), rs(false, true), rs(true, true)];

fn stored(stopped: bool) -> Stored {
    Stored {
        slot: Slot::A,
        seq: 1,
        name: "press".into(),
        source: "PROGRAM press\nEND_PROGRAM\n".into(),
        map: String::new(),
        stopped,
    }
}

#[test]
fn boot_starts_a_stored_program_unless_its_record_says_stopped() {
    assert!(starts_at_boot(Some(&stored(false))));
    assert!(!starts_at_boot(Some(&stored(true))));
    // No record, or two bad ones: nothing to start.
    assert!(!starts_at_boot(None));
    assert!(!starts_at_boot(
        choose(&[0xFF; SLOT_LEN], &[0; SLOT_LEN]).as_ref()
    ));
}

/// Every transition there is: the state, the event, the state once the
/// write is on flash, and the write.
#[test]
fn the_transitions() {
    let running = rs(false, false);
    let stopped = rs(true, false);
    let carried = rs(true, true);
    // Running, with a record that says stopped: no clear has reached flash.
    let behind = rs(false, true);
    for (from, event, to, write) in [
        (running, Event::Run, running, None),
        (running, Event::Stop, stopped, None),
        (running, Event::Restart, running, None),
        (running, Event::DeployAccepted, running, None),
        (running, Event::DeployRefused, running, None),
        (running, Event::SelfRestart, running, None),
        (stopped, Event::Run, running, None),
        (stopped, Event::Stop, stopped, None),
        (stopped, Event::Restart, running, None),
        (stopped, Event::DeployAccepted, running, None),
        (stopped, Event::DeployRefused, stopped, None),
        (stopped, Event::SelfRestart, carried, Some(true)),
        (carried, Event::Run, running, Some(false)),
        (carried, Event::Stop, carried, None),
        (carried, Event::Restart, running, Some(false)),
        (carried, Event::DeployAccepted, running, Some(false)),
        (carried, Event::DeployRefused, carried, None),
        (carried, Event::SelfRestart, carried, None),
        (behind, Event::Run, running, Some(false)),
        (behind, Event::Stop, carried, None),
        (behind, Event::Restart, running, Some(false)),
        (behind, Event::DeployAccepted, running, Some(false)),
        (behind, Event::DeployRefused, behind, None),
        // Only Run, Restart and an accepted deploy clear the flag.
        (behind, Event::SelfRestart, behind, None),
    ] {
        assert_eq!(next(from, event), (to, write), "{from:?}, {event:?}");
    }
}

/// `recorded` is what flash says once the write is done: the written flag,
/// else what it was. A write never repeats what is already there.
#[test]
fn a_write_is_asked_for_only_when_the_record_changes() {
    for s in STATES {
        for e in EVENTS {
            let (to, write) = next(s, e);
            assert_ne!(write, Some(s.recorded), "{s:?}, {e:?}: nothing changes");
            assert_eq!(to.recorded, write.unwrap_or(s.recorded), "{s:?}, {e:?}");
        }
    }
}

#[test]
fn a_stop_never_waits_for_flash_and_always_stops() {
    for s in STATES {
        assert_eq!(next(s, Event::Stop), (rs(true, s.recorded), None), "{s:?}");
    }
}

#[test]
fn a_refused_deploy_changes_nothing() {
    for s in STATES {
        assert_eq!(next(s, Event::DeployRefused), (s, None), "{s:?}");
    }
}

/// How the signatures say "do not restart": a stopped node with no stop on
/// flash is asked for a write, every time, until flash says stopped.
#[test]
fn a_restart_goes_ahead_only_once_flash_says_what_boot_must_do() {
    for s in STATES {
        let may_restart = next(s, Event::SelfRestart).1.is_none();
        assert_eq!(may_restart, !s.stopped || s.recorded, "{s:?}");
    }
    let s = rs(true, false);
    let (done, write) = next(s, Event::SelfRestart);
    assert_eq!(write, Some(true));
    // The write failed, so the state is as it was: it is asked for again.
    assert_eq!(next(s, Event::SelfRestart), (done, Some(true)));
    // It worked: there is nothing more to write, and the node may restart.
    assert_eq!(next(done, Event::SelfRestart), (done, None));
}

/// A map save was accepted on a running machine, and the stop came before
/// the restart.
#[test]
fn a_stop_after_the_save_reopens_the_question() {
    let (saved, write) = next(rs(false, false), Event::SelfRestart);
    assert_eq!((saved, write), (rs(false, false), None));
    let (s, _) = next(saved, Event::Stop);
    assert_eq!(next(s, Event::SelfRestart), (rs(true, true), Some(true)));
}

// --- The rules over real frames, with power cuts and failed writes.

/// What becomes of one write.
#[derive(Debug, Clone, Copy)]
enum Flash {
    Lands,
    /// Reported as failed; part of it is in the slot.
    FailsTorn(Index),
    /// Reported as failed, and all of it is on flash.
    FailsButLands,
    /// The power goes part of the way through.
    CutTorn(Index),
    /// The power goes as the last byte is in.
    CutAfter,
}

impl Flash {
    const fn lands(self) -> bool {
        matches!(self, Self::Lands | Self::FailsButLands | Self::CutAfter)
    }

    const fn after(self) -> After {
        match self {
            Self::Lands => After::Ok,
            Self::FailsTorn(_) | Self::FailsButLands => After::Failed,
            Self::CutTorn(_) | Self::CutAfter => After::Cut,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Ok,
    Failed,
    Cut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Run,
    Restart,
    Stop,
    Deploy,
    RefusedDeploy,
    SaveMap,
    /// A settings save or a firmware update: a restart, no program frame.
    SaveOther,
    PowerCut,
}

#[derive(Debug, Clone, Copy)]
struct Step {
    op: Op,
    /// The first write, if the step makes one, and any after it.
    flash: [Flash; 2],
    /// A Stop arrives while the first write is under way.
    stop_in_write: bool,
    /// A Stop arrives after a save's writes, before the restart.
    stop_before_restart: bool,
}

/// What a record says: its program, its map and the flag.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Record {
    source: String,
    map: String,
    stopped: bool,
}

/// What a test can see of a node.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    record: Option<Record>,
    loaded: bool,
    running: bool,
    writes: usize,
    boots: usize,
}

/// A node: two slots of flash, the state in RAM, and the caller's rules at
/// the head of this file.
struct Node {
    slots: [Vec<u8>; 2],
    now: RunState,
    loaded: bool,
    writes: usize,
    boots: usize,
}

impl Node {
    fn new(record: Option<&Record>) -> Self {
        let mut n = Self {
            slots: [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]],
            now: rs(false, false),
            loaded: false,
            writes: 0,
            boots: 0,
        };
        if let Some(r) = record {
            assert_eq!(n.write(r, Flash::Lands), After::Ok);
        }
        n.writes = 0;
        n.boot();
        n.boots = 0;
        n
    }

    fn stored(&self) -> Option<Stored> {
        choose(&self.slots[0], &self.slots[1])
    }

    fn record(&self) -> Record {
        self.stored().map_or_else(Record::default, |s| Record {
            source: s.source,
            map: s.map,
            stopped: s.stopped,
        })
    }

    fn boot(&mut self) {
        let stored = self.stored();
        let flag = stored.as_ref().is_some_and(|s| s.stopped);
        self.now = rs(flag, flag);
        self.loaded = stored.as_ref().is_some_and(|s| !s.source.is_empty());
        if self.loaded {
            assert_eq!(
                starts_at_boot(stored.as_ref()),
                !flag,
                "boot and the record disagree: {stored:?}"
            );
        }
        self.boots += 1;
    }

    fn write(&mut self, r: &Record, flash: Flash) -> After {
        let (slot, seq) = program::next(self.stored().as_ref());
        let mut whole = vec![0xFF; SLOT_LEN];
        let len = encode("press", &r.source, &r.map, r.stopped, seq, &mut whole).unwrap();
        if let Flash::FailsTorn(at) | Flash::CutTorn(at) = flash {
            whole[at.index(len)..].fill(0xFF);
        }
        self.slots[usize::from(slot == Slot::B)] = whole;
        self.writes += 1;
        flash.after()
    }

    /// Writes a frame with the flag `recorded`; a Stop may arrive meanwhile.
    /// False if what asked for the write must not go on.
    fn commit(&mut self, mut r: Record, recorded: bool, flash: Flash, stop: bool) -> bool {
        r.stopped = recorded;
        let after = self.write(&r, flash);
        if stop {
            self.stop();
        }
        match after {
            After::Ok => self.now.recorded = recorded,
            After::Failed => self.now.recorded = self.stored().is_some_and(|s| s.stopped),
            After::Cut => self.boot(),
        }
        after == After::Ok
    }

    fn stop(&mut self) {
        if self.loaded {
            let (to, write) = next(self.now, Event::Stop);
            assert_eq!(write, None, "a Stop asked for a write");
            self.now = to;
        }
    }

    fn start(&mut self, event: Event, frame: Option<Record>, step: &Step) {
        let (to, write) = next(self.now, event);
        let deploy = frame.is_some();
        if deploy || write.is_some() {
            let frame = frame.unwrap_or_else(|| self.record());
            if !self.commit(frame, to.recorded, step.flash[0], step.stop_in_write) {
                return;
            }
            self.loaded = true;
            // A program being deployed for the first time cannot be
            // stopped until it is there; then the Stop is its.
            if step.stop_in_write {
                self.stop();
                return;
            }
        }
        self.now = to;
    }

    fn save(&mut self, map: Option<String>, step: &Step) {
        let mut flash = step.flash.iter().copied();
        let (to, write) = next(self.now, Event::SelfRestart);
        if map.is_some() || write.is_some() {
            let mut frame = self.record();
            frame.map = map.unwrap_or(frame.map);
            let how = flash.next().unwrap();
            if !self.commit(frame, to.recorded, how, step.stop_in_write) {
                return;
            }
        }
        if step.stop_before_restart {
            self.stop();
        }
        // Nothing arrives from here on, so one write settles it: a rule
        // that asks again would keep the node from ever restarting.
        let mut asked = 0;
        while let (to, Some(_)) = next(self.now, Event::SelfRestart) {
            asked += 1;
            assert_eq!(asked, 1, "asked again after its write: {:?}", self.now);
            let how = flash.next().unwrap_or(Flash::Lands);
            if !self.commit(self.record(), to.recorded, how, false) {
                return;
            }
        }
        self.boot();
    }

    fn step(&mut self, k: usize, step: &Step) {
        match step.op {
            Op::Run if self.loaded => self.start(Event::Run, None, step),
            Op::Restart if self.loaded => self.start(Event::Restart, None, step),
            Op::Run | Op::Restart => {} // 404: there is no program
            Op::Stop => self.stop(),
            Op::Deploy => {
                let mut frame = self.record();
                frame.source = format!("PROGRAM p{k}\nEND_PROGRAM\n");
                self.start(Event::DeployAccepted, Some(frame), step);
            }
            Op::RefusedDeploy => {
                let (to, write) = next(self.now, Event::DeployRefused);
                assert_eq!(write, None);
                self.now = to;
            }
            Op::SaveMap => self.save(Some(format!("# map {k}\n")), step),
            Op::SaveOther => self.save(None, step),
            Op::PowerCut => self.boot(),
        }
    }

    fn seen(&self) -> Seen {
        Seen {
            record: self.stored().map(|_| self.record()),
            loaded: self.loaded,
            running: self.loaded && !self.now.stopped,
            writes: self.writes,
            boots: self.boots,
        }
    }
}

/// The same node with no `runstate` and no frames: a record that a write
/// replaces whole or not at all, and the rules as an engineer would say
/// them.
struct Model {
    record: Option<Record>,
    loaded: bool,
    running: bool,
    writes: usize,
    boots: usize,
}

impl Model {
    fn new(record: Option<Record>) -> Self {
        let mut m = Self {
            record,
            loaded: false,
            running: false,
            writes: 0,
            boots: 0,
        };
        m.boot();
        m.boots = 0;
        m
    }

    fn boot(&mut self) {
        self.loaded = self.record.as_ref().is_some_and(|r| !r.source.is_empty());
        self.running = self.loaded && self.record.as_ref().is_some_and(|r| !r.stopped);
        self.boots += 1;
    }

    fn now(&self) -> Record {
        self.record.clone().unwrap_or_default()
    }

    /// Writes `r`, unless flash holds just that. True: carry on.
    fn write(&mut self, r: Record, flash: Flash, stop: bool) -> Option<bool> {
        if self.now() == r {
            return None;
        }
        self.writes += 1;
        if flash.lands() {
            self.record = Some(r);
        }
        if stop {
            self.running = false;
        }
        if flash.after() == After::Cut {
            self.boot();
        }
        Some(flash.after() == After::Ok)
    }

    fn start(&mut self, mut r: Record, step: &Step) {
        r.stopped = false;
        match self.write(r, step.flash[0], step.stop_in_write) {
            Some(false) => {}
            Some(true) => (self.loaded, self.running) = (true, !step.stop_in_write),
            None => self.running = true,
        }
    }

    /// A restart on purpose: a stopped program's record says so first.
    fn save(&mut self, mut r: Record, step: &Step) {
        let mut flash = step.flash.iter().copied().peekable();
        r.stopped |= self.loaded && !self.running;
        match self.write(r, *flash.peek().unwrap(), step.stop_in_write) {
            Some(false) => return,
            Some(true) => _ = flash.next(),
            None => {}
        }
        if step.stop_before_restart {
            self.running = false;
        }
        let mut again = self.now();
        again.stopped |= self.loaded && !self.running;
        let how = flash.next().unwrap_or(Flash::Lands);
        if self.write(again, how, false) != Some(false) {
            self.boot();
        }
    }

    fn step(&mut self, k: usize, step: &Step) {
        let mut r = self.now();
        match step.op {
            Op::Run | Op::Restart if self.loaded => self.start(r, step),
            Op::Run | Op::Restart | Op::RefusedDeploy => {}
            Op::Stop => self.running = false,
            Op::Deploy => {
                r.source = format!("PROGRAM p{k}\nEND_PROGRAM\n");
                self.start(r, step);
            }
            Op::SaveMap => {
                r.map = format!("# map {k}\n");
                self.save(r, step);
            }
            Op::SaveOther => self.save(r, step),
            Op::PowerCut => self.boot(),
        }
    }

    fn seen(&self) -> Seen {
        Seen {
            record: self.record.clone(),
            loaded: self.loaded,
            running: self.running,
            writes: self.writes,
            boots: self.boots,
        }
    }
}

fn flash() -> impl Strategy<Value = Flash> {
    prop_oneof![
        6 => Just(Flash::Lands),
        1 => any::<Index>().prop_map(Flash::FailsTorn),
        1 => Just(Flash::FailsButLands),
        1 => any::<Index>().prop_map(Flash::CutTorn),
        1 => Just(Flash::CutAfter),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let op = prop_oneof![
        1 => Just(Op::Run),
        1 => Just(Op::Restart),
        3 => Just(Op::Stop),
        1 => Just(Op::Deploy),
        1 => Just(Op::RefusedDeploy),
        2 => Just(Op::SaveMap),
        2 => Just(Op::SaveOther),
        2 => Just(Op::PowerCut),
    ];
    let rare = || proptest::bool::weighted(0.2);
    (op, [flash(), flash()], rare(), rare()).prop_map(|(op, flash, stop_in_write, stop_before_restart)| {
        Step {
            op,
            flash,
            stop_in_write,
            stop_before_restart,
        }
    })
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    proptest::collection::vec(step(), 1..40)
}

fn start_records() -> impl Strategy<Value = Option<Record>> {
    let record = |source: &str, stopped| {
        Some(Record {
            source: source.into(),
            map: "# map\n".into(),
            stopped,
        })
    };
    prop_oneof![
        1 => Just(None),
        1 => Just(record("", false)),
        3 => Just(record("PROGRAM p\nEND_PROGRAM\n", false)),
        2 => Just(record("PROGRAM p\nEND_PROGRAM\n", true)),
    ]
}

const fn plain(op: Op) -> Step {
    Step {
        op,
        flash: [Flash::Lands; 2],
        stop_in_write: false,
        stop_before_restart: false,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// After every step the node is where the model is: the record whole
    /// (program, map and flag together), running or not, the writes it
    /// made and the restarts it did.
    #[test]
    fn a_node_does_what_the_model_does(start in start_records(), steps in steps()) {
        let mut node = Node::new(start.as_ref());
        let mut model = Model::new(start);
        prop_assert_eq!(node.seen(), model.seen());
        for (k, s) in steps.iter().enumerate() {
            let before = node.seen();
            node.step(k, s);
            model.step(k, s);
            prop_assert_eq!(node.seen(), model.seen(), "step {}: {:?} from {:?}", k, s, before);
        }
    }

    /// A stop carried across a restart holds through power cuts, further
    /// saves, more stops and refused deploys, whatever the writes do.
    #[test]
    fn a_carried_stop_holds_until_someone_starts_it(
        by_map in any::<bool>(), steps in steps(),
        clear in prop::sample::select(vec![Op::Run, Op::Restart, Op::Deploy]),
    ) {
        let mut node = Node::new(Some(&Record {
            source: "PROGRAM p\nEND_PROGRAM\n".into(), map: String::new(), stopped: false,
        }));
        prop_assert!(node.seen().running);
        node.step(1000, &plain(Op::Stop));
        node.step(1001, &plain(if by_map { Op::SaveMap } else { Op::SaveOther }));
        prop_assert_eq!(node.boots, 1, "it restarted");
        for (k, s) in steps.iter().enumerate() {
            if !matches!(s.op, Op::Run | Op::Restart | Op::Deploy) {
                node.step(k, s);
                prop_assert!(!node.seen().running, "step {}: {:?} started the machine", k, s);
            }
        }
        node.step(1002, &plain(clear));
        prop_assert!(node.seen().running);
        for op in [Op::PowerCut, Op::SaveMap, Op::SaveOther, Op::PowerCut] {
            node.step(1003, &plain(op));
            prop_assert!(node.seen().running, "{:?} after {:?}", op, clear);
        }
    }

    /// From any history, a stopped node whose restart cannot be recorded
    /// does not restart, and one that does restart comes back stopped.
    #[test]
    fn a_stopped_node_restarts_only_into_a_stop(
        start in start_records(), steps in steps(), save in step(), by_map in any::<bool>(),
    ) {
        let mut node = Node::new(start.as_ref());
        for (k, s) in steps.iter().enumerate() {
            node.step(k, s);
        }
        node.step(1000, &plain(Op::Stop));
        prop_assume!(node.loaded);
        let boots = node.boots;
        let mut save = save;
        save.op = if by_map { Op::SaveMap } else { Op::SaveOther };
        let carried = node.now.recorded;
        node.step(1001, &save);
        match save.flash[0].after() {
            After::Ok => {
                prop_assert_eq!(node.boots, boots + 1);
                prop_assert!(!node.seen().running);
            }
            After::Failed if by_map || !carried => {
                prop_assert_eq!(node.boots, boots, "its write failed and it restarted");
                prop_assert!(!node.seen().running);
            }
            // A power cut in the middle of the write: a stop that was
            // carried before holds. One that was not is a plain power cut.
            _ => prop_assert!(!carried || !node.seen().running),
        }
    }
}

// --- The cases one at a time, so a failure has a name.

fn machine(stopped: bool) -> Node {
    Node::new(Some(&Record {
        source: "PROGRAM p\nEND_PROGRAM\n".into(),
        map: "# old\n".into(),
        stopped,
    }))
}

/// `next` asks for no write here, and the save writes all the same: the
/// frame carries the stop on.
#[test]
fn a_second_map_save_keeps_a_carried_stop() {
    let mut n = machine(true);
    for k in 1..4 {
        n.step(k, &plain(Op::SaveMap));
        let want = Record {
            source: "PROGRAM p\nEND_PROGRAM\n".into(),
            map: format!("# map {k}\n"),
            stopped: true,
        };
        assert_eq!(n.record(), want);
        assert_eq!((n.writes, n.boots, n.seen().running), (k, k, false));
    }
}

#[test]
fn a_stop_with_no_restart_is_lost_to_a_power_cut_as_before() {
    let mut n = machine(false);
    n.step(1, &plain(Op::Stop));
    assert_eq!((n.writes, n.seen().running), (0, false));
    n.step(2, &plain(Op::PowerCut));
    assert!(n.seen().running);
}

#[test]
fn a_stop_between_the_save_and_the_restart_is_kept() {
    for op in [Op::SaveMap, Op::SaveOther] {
        let mut n = machine(false);
        n.step(
            1,
            &Step {
                stop_before_restart: true,
                ..plain(op)
            },
        );
        assert_eq!((n.boots, n.seen().running), (1, false), "{op:?}");
        n.step(2, &plain(Op::PowerCut));
        assert!(!n.seen().running, "{op:?}");
    }
    // And one while the map is being written.
    let mut n = machine(false);
    n.step(
        1,
        &Step {
            stop_in_write: true,
            ..plain(Op::SaveMap)
        },
    );
    assert_eq!((n.boots, n.seen().running), (1, false));
}

#[test]
fn a_stop_while_a_start_is_being_written_wins() {
    for op in [Op::Run, Op::Restart, Op::Deploy] {
        let mut n = machine(true);
        n.step(
            1,
            &Step {
                stop_in_write: true,
                ..plain(op)
            },
        );
        assert_eq!((n.writes, n.seen().running), (1, false), "{op:?}");
        n.step(2, &plain(Op::SaveOther));
        assert!(!n.seen().running, "{op:?}: it is carried across a restart");
    }
}

/// A Run whose write was reported as failed is refused. If flash took it
/// after all, the record says running while the machine is stopped, so
/// the next restart must write the stop again.
#[test]
fn a_run_that_failed_but_reached_flash_does_not_start_the_machine_later() {
    let mut n = machine(true);
    n.step(
        1,
        &Step {
            flash: [Flash::FailsButLands, Flash::Lands],
            ..plain(Op::Run)
        },
    );
    assert!(!n.seen().running, "the Run was refused");
    assert_eq!(n.now, rs(true, false), "flash, read back, says running");
    n.step(2, &plain(Op::SaveOther));
    assert_eq!((n.boots, n.seen().running), (1, false));
}

/// A node with no program saves its settings and its map and restarts:
/// there is no stop to write, so nothing can hold the restart up.
#[test]
fn a_node_with_no_program_restarts_freely() {
    let mut n = Node::new(None);
    n.step(1, &plain(Op::SaveOther));
    assert_eq!((n.writes, n.boots, n.stored()), (0, 1, None));
    n.step(2, &plain(Op::SaveMap));
    assert_eq!((n.writes, n.boots, n.record().stopped), (1, 2, false));
    n.step(3, &plain(Op::Deploy));
    assert!(n.seen().running, "the first program runs once it is deployed");
    n.step(4, &plain(Op::PowerCut));
    assert!(n.seen().running);
}

/// Writes are the stops carried and the starts that clear them, whatever
/// else happens in between.
#[test]
fn flash_wear_is_one_write_a_carry_and_one_a_clear() {
    let mut n = machine(false);
    for round in 1..=50 {
        for op in [Op::Stop, Op::Run, Op::Restart, Op::RefusedDeploy, Op::SaveOther] {
            n.step(0, &plain(op));
        }
        assert_eq!(n.writes, 2 * (round - 1), "no carried stop, no write");
        for op in [Op::Stop, Op::Stop, Op::SaveOther, Op::SaveOther, Op::PowerCut] {
            n.step(0, &plain(op));
        }
        assert_eq!(n.writes, 2 * round - 1, "the carry");
        for op in [Op::Run, Op::Run, Op::PowerCut, Op::SaveOther] {
            n.step(0, &plain(op));
        }
        assert_eq!(n.writes, 2 * round, "the clear");
    }
}
