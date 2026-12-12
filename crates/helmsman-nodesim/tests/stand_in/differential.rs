//! Round 3: the stand-in against nodecore's own `Sequence`, the rules both
//! firmwares run every request through since #761.
//!
//! The same script goes to the stand-in over its API and to a model here
//! that drives the real `helmsman_nodecore::sequence::Sequence` the way
//! the P4's Runner does (node.rs:272-442 at boot, 788-1167 for the steps),
//! with flash as the two `program::SLOT_LEN` slots of `program::encode`
//! and `program::select`. After each request the two must agree on the
//! status of the reply, on what is loaded and whether it scans, and on
//! `GET /api/node`'s `stopped`. A stand-in that keeps rules of its own
//! instead of the sequence's parts from it on some script.
//!
//! The model leaves out what these scripts never reach: faults, saves,
//! lists, settings, updates and failed writes (the tests beside this one
//! cover those against the firmware's replies).

use helmsman_nodecore::program::{self, Found, SLOT_LEN};
use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::runstate::{self, Boot, OnFlash};
use helmsman_nodecore::sequence::{Answer, Ask, Compiled, Done, Refused, Sequence, Step, Ticket, What};
use serde_json::{Value, json};

use crate::fixtures::{BROKEN, LIT, MAP_SIM, PRESS};
use crate::harness::{Sim, Start, wait, when};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Run,
    Restart,
    Stop,
    Deploy(&'static str),
    PowerCycle,
    /// Moves the node's clock on by a minute.
    Minute,
}

fn source_of(name: &str) -> &'static str {
    match name {
        "press" => PRESS,
        "lit" => LIT,
        "broken" => BROKEN,
        other => panic!("no program {other}"),
    }
}

struct Model {
    slots: [Vec<u8>; 2],
    seq: Sequence,
    /// The program loaded: name and source.
    loaded: Option<(String, String)>,
    /// The one loaded before the deploy under way.
    before: Option<(String, String)>,
    jobs: Vec<(Ticket, (String, String))>,
    now_ms: u64,
}

impl Model {
    /// Flash as `--program press --io-map` leaves it: the program on two
    /// records in a row, both saying stopped.
    fn new() -> Self {
        let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
        for (i, slot) in slots.iter_mut().enumerate() {
            let seq = u32::try_from(i + 1).unwrap();
            program::encode("press", PRESS, MAP_SIM, true, seq, slot).unwrap();
        }
        let found = program::select(&slots[0], &slots[1]);
        let seq = Sequence::boot(
            &found,
            Boot {
                loads: true,
                map_ok: true,
                cause: Cause::PowerOn,
                was_running: Some(false),
            },
        );
        let mut m = Self {
            slots,
            seq,
            loaded: None,
            before: None,
            jobs: Vec::new(),
            now_ms: 0,
        };
        m.boot();
        m
    }

    fn found(&self) -> Found {
        program::select(&self.slots[0], &self.slots[1])
    }

    fn stored(&self) -> Option<(String, String)> {
        program::choose(&self.slots[0], &self.slots[1])
            .filter(|s| !s.source.trim().is_empty())
            .map(|s| (s.name, s.source))
    }

    /// A power-on: what is in RAM is gone, flash is what it is
    /// (node.rs:272-442, runstate.rs `before_compile`).
    fn boot(&mut self) {
        let found = self.found();
        let early = runstate::before_compile(&found, Cause::PowerOn, true);
        if early.write {
            self.write(What::Stored, true);
        }
        let found = self.found();
        let stored = self.stored();
        let loads = stored.as_ref().is_some_and(|(_, s)| s != BROKEN);
        self.seq = Sequence::boot(
            &found,
            Boot {
                loads,
                map_ok: true,
                cause: Cause::PowerOn,
                was_running: early.was_running,
            },
        );
        self.loaded = stored.filter(|_| loads);
        (self.before, self.now_ms) = (None, 0);
        self.jobs.clear();
        assert!(!self.seq.scans(), "the model's boot started the program");
    }

    fn write(&mut self, what: What, stopped: bool) {
        let current = program::choose(&self.slots[0], &self.slots[1]);
        let (slot, n) = program::next(current.as_ref());
        let (mut name, mut source, map) = current.map_or_else(
            || (String::new(), String::new(), MAP_SIM.to_string()),
            |s| (s.name, s.source, s.map),
        );
        match what {
            What::Stored => {}
            What::Deploy(t) => {
                let (_, job) = self.jobs.iter().find(|(j, _)| *j == t).expect("the deploy's job");
                (name, source) = job.clone();
            }
            other => panic!("the script reached a write of {other:?}, which this model does not carry out"),
        }
        let mut frame = vec![0xFF; SLOT_LEN];
        program::encode(&name, &source, &map, stopped, n, &mut frame).unwrap();
        // The slot `next` names, by where it sits: the first one is where
        // `next` puts a first record.
        let first = program::offset(program::next(None).0);
        self.slots[usize::from(program::offset(slot) != first)] = frame;
    }

    /// Carries out every step the sequence has, as the Runner does.
    fn drain(&mut self) {
        for _ in 0..1000 {
            let Some(step) = self.seq.poll() else { return };
            match step {
                Step::Zero | Step::Start { .. } => {}
                Step::AwaitZeros => self.seq.done(Done::Zeros),
                Step::Compile(t) => {
                    let (_, job) = self
                        .jobs
                        .iter()
                        .find(|(j, _)| *j == t)
                        .expect("the deploy's job")
                        .clone();
                    let compiled = if job.1 == BROKEN {
                        // node.rs:984-997: the program before is loaded again.
                        Compiled::Refused {
                            restored: self.loaded.is_some(),
                        }
                    } else {
                        self.before = self.loaded.replace(job);
                        Compiled::Fits
                    };
                    self.seq.done(Done::Compiled(compiled));
                }
                Step::Restore => {
                    self.loaded = self.before.take();
                    let kept = self.loaded.is_some() && self.loaded == self.stored();
                    let loaded = self.loaded.is_some();
                    self.seq.done(Done::Restored { loaded, kept });
                }
                Step::Write { what, stopped } => {
                    self.write(what, stopped);
                    let kept = self.loaded.is_some() && self.loaded == self.stored();
                    let recorded = self.found().recorded();
                    self.seq.done(Done::Wrote(OnFlash {
                        ok: true,
                        recorded,
                        kept,
                    }));
                }
                other => panic!("the script reached {other:?}, which this model does not carry out"),
            }
        }
        panic!("the sequence did not settle in 1000 steps");
    }

    fn refused(r: Refused) -> u16 {
        helmsman_nodecore::router::refusal(r).0
    }

    /// The status the firmware answers `op` with (server.rs:384-416,
    /// 500-563), and what the model does with it.
    fn apply(&mut self, op: Op) -> Option<u16> {
        match op {
            Op::PowerCycle => {
                self.boot();
                None
            }
            Op::Minute => {
                self.now_ms += 60_000;
                None
            }
            Op::Stop => {
                if self.loaded.is_none() {
                    return Some(404);
                }
                let t = self
                    .seq
                    .ask(Ask::Stop, self.now_ms)
                    .expect("a Stop is always taken");
                self.drain();
                Some(match self.seq.answer(t) {
                    Some(Answer::Stopped { saved: true }) => 200,
                    other => panic!("a Stop the model could not answer: {other:?}"),
                })
            }
            Op::Run | Op::Restart => {
                if self.loaded.is_none() {
                    return Some(404);
                }
                let ask = if op == Op::Run { Ask::Run } else { Ask::Restart };
                let t = match self.seq.ask(ask, self.now_ms) {
                    Ok(t) => t,
                    Err(r) => return Some(Self::refused(r)),
                };
                self.drain();
                Some(match self.seq.answer(t) {
                    Some(Answer::Running { .. }) => 200,
                    Some(Answer::Faulted | Answer::NotSaved { .. }) => 500,
                    Some(Answer::Cancelled) => 409,
                    other => panic!("a {op:?} the model could not answer: {other:?}"),
                })
            }
            Op::Deploy(name) => {
                let t = match self.seq.ask(Ask::Deploy, self.now_ms) {
                    Ok(t) => t,
                    Err(r) => return Some(Self::refused(r)),
                };
                self.jobs
                    .push((t, (name.to_string(), source_of(name).to_string())));
                self.drain();
                Some(match self.seq.answer(t) {
                    Some(Answer::Running { kept: true }) => 201,
                    Some(Answer::Running { kept: false }) => 202,
                    Some(Answer::DeployRefused) => 422,
                    Some(Answer::Faulted | Answer::NotSaved { .. }) => 500,
                    Some(Answer::Cancelled) => 409,
                    other => panic!("a deploy the model could not answer: {other:?}"),
                })
            }
        }
    }

    fn module(&self) -> Value {
        self.loaded.as_ref().map_or(Value::Null, |(n, _)| json!(n))
    }

    fn run(&self) -> &'static str {
        match (&self.loaded, self.seq.scans()) {
            (None, _) => "none",
            (Some(_), true) => "running",
            (Some(_), false) => "stopped",
        }
    }

    fn stopped(&self) -> Value {
        self.seq
            .stopped()
            .map_or(Value::Null, |s| json!({ "why": s.why.word(), "saved": s.saved }))
    }
}

/// Sends `op` to the stand-in; the status of its reply, if it has one.
fn send(sim: &Sim, model: &Model, op: Op) -> Option<u16> {
    let name = model
        .loaded
        .as_ref()
        .map_or("press", |(n, _)| n.as_str())
        .to_string();
    match op {
        Op::Run => Some(sim.control(&name, "run").status),
        Op::Restart => Some(sim.control(&name, "restart").status),
        Op::Stop => Some(sim.control(&name, "stop").status),
        Op::Deploy(n) => Some(sim.deploy(n, source_of(n)).status),
        Op::PowerCycle => {
            sim.power_cycle();
            None
        }
        Op::Minute => {
            sim.advance(60_000);
            None
        }
    }
}

fn play(script: &[Op], label: &str) {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    let mut model = Model::new();
    for (i, &op) in script.iter().enumerate() {
        let want = model.apply(op);
        let got = send(&sim, &model, op);
        let at = format!("{label}, op {i} {op:?}, after {:?}", &script[..i]);
        assert_eq!(got, want, "{at}: the reply's status");
        let want = json!({ "module": model.module(), "run": model.run(), "stopped": model.stopped() });
        wait(
            &format!("the stand-in to agree with the sequence at {label} op {i}"),
            || {
                let s = sim.state();
                let got = json!({ "module": s["module"], "run": s["run"], "stopped": sim.stopped() });
                when(
                    got == want,
                    json!({ "stand-in": got, "sequence": want, "at": at }),
                )
            },
        );
    }
}

/// A fixed generator, so a failing script comes back the same.
fn script(seed: u64, len: usize) -> Vec<Op> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            match (x >> 33) % 100 {
                0..25 => Op::Run,
                25..50 => Op::Stop,
                50..63 => Op::Restart,
                63..71 => Op::Deploy("press"),
                71..79 => Op::Deploy("lit"),
                79..87 => Op::Deploy("broken"),
                87..94 => Op::PowerCycle,
                _ => Op::Minute,
            }
        })
        .collect()
}

#[test]
fn the_stand_in_answers_as_the_sequence_does_on_generated_scripts() {
    for seed in [1_u64, 7, 42, 1009, 65_537, 0xDEAD_BEEF] {
        play(&script(seed, 30), &format!("seed {seed}"));
    }
}

/// The start budget and the restarts that cost nothing, which a short
/// generated script seldom reaches.
#[test]
fn the_stand_in_spends_and_refills_starts_as_the_sequence_does() {
    let mut s = Vec::new();
    for _ in 0..21 {
        s.extend([Op::Run, Op::Restart, Op::Stop]);
    }
    s.extend([
        Op::Deploy("lit"),
        Op::Minute,
        Op::Deploy("lit"),
        Op::Run,
        Op::Stop,
        Op::Run,
    ]);
    s.extend([
        Op::PowerCycle,
        Op::Run,
        Op::Restart,
        Op::Deploy("broken"),
        Op::Stop,
        Op::Deploy("broken"),
    ]);
    play(&s, "budget");
}

/// Deploys that do not compile on a running, a stopped and an empty node,
/// and a power cut after each.
#[test]
fn the_stand_in_refuses_deploys_as_the_sequence_does() {
    let s = [
        Op::Deploy("broken"),
        Op::Run,
        Op::Deploy("broken"),
        Op::PowerCycle,
        Op::Deploy("lit"),
        Op::Deploy("broken"),
        Op::Stop,
        Op::Deploy("broken"),
        Op::PowerCycle,
        Op::Run,
        Op::PowerCycle,
        Op::Stop,
        Op::Restart,
    ];
    play(&s, "refused deploys");
}
