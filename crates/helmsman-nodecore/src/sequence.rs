//! The order a node carries requests out in, as a step machine both
//! firmwares drive: [`Sequence::ask`] takes a request (or refuses it),
//! [`Sequence::poll`] says what to do next, and [`Sequence::done`] reports
//! how it went. No socket, flash or clock in here: the firmware does the
//! steps, so the order is the same on every board and is tested on the
//! host.
//!
//! The rules it keeps:
//! - A Stop is always taken and never cancelled. Its zero comes from the
//!   next poll, whatever else is under way; it cancels a Run, Restart or
//!   deploy that has not started; then it lets the zeros reach the devices
//!   ([`crate::zeros`]) and writes "stopped" down, and its answer says
//!   whether that is on flash.
//! - Run, Restart and a deploy write "running" before the program starts,
//!   and start only once flash is known to say so.
//! - Every planned restart (a list save, a settings save, an update) zeroes
//!   the outputs, waits for them, and resets only with flash saying
//!   stopped, so it comes back stopped. Nothing starts at boot
//!   ([`crate::runstate`]).
//! - Nothing is written over two program slots that do not read
//!   ([`Sequence::unreadable`]): a Stop there answers not saved, and a
//!   settings save or an update is not done, until a deploy writes a
//!   program.
//! - One start, deploy or save at a time; any number of Stops.
//! - Starts are limited by a budget ([`START_BURST`], then one every
//!   [`START_EVERY_MS`]), so repeated requests cannot wear the flash out.
//!   Stops never wait for it.
//!
//! The caller's side: do [`Step::Zero`], [`Step::Start`] and
//! [`Step::Reset`] in the same lock hold as the poll that gave them (they
//! need no [`Sequence::done`]); report every other step with
//! [`Sequence::done`], and the fetch of [`Step::Fetch`] with
//! [`Sequence::fetched`]. Scan only while [`Sequence::scans`] is true.

use alloc::vec::Vec;
use core::cell::Cell;
use core::fmt;

use crate::program::Found;
use crate::runstate::{self, Boot, OnFlash, RunState, Stopped, Why};

/// Starts the budget allows at once.
pub const START_BURST: u32 = 20;
/// Once the burst is spent, one more start every this many ms.
pub const START_EVERY_MS: u64 = 60_000;
/// Answers kept at most (about 600 bytes), however requests arrive. Only
/// once the log is full does an answer go: first one past every reply's
/// wait ([`ANSWER_KEEP_MS`]), then a Stop's (one read already first), then
/// one read already that is not a start's, and only then the oldest.
/// Stops are the only requests that come in a flood (never refused, never
/// queued), and a Stop's reply reads its answer within one 10 ms poll, so
/// four connections leave at most four unread. Every other request is one
/// job at a time and holds its connection until its reply, so 24 answers
/// that are not Stops' take more than a reply's wait to arrive unless
/// starts come faster than about 48 a second.
pub const ANSWERS_KEPT: usize = 24;
/// An answer this old (by the clock [`Sequence::ask`] is given) is past
/// every reply's wait: a deploy's is 5 s, a start's 5 s and then 500 ms
/// for its first scan. Twice that and more, for slack.
pub const ANSWER_KEEP_MS: u64 = 15_000;

/// One request taken; its answer is read with [`Sequence::answer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(u32);

impl fmt::Display for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// What a save writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Save {
    /// The I/O list (`PUT /api/io_map`).
    Map,
    /// The settings.
    Other,
}

/// A request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Stop,
    Run,
    Restart,
    /// A program on the list the node has.
    Deploy,
    /// A program with a new list, in one frame (`POST /api/deploy`).
    DeployMap,
    Save(Save),
    /// A firmware update.
    Update,
}

/// Why a request was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Another start, deploy or save is under way.
    Busy,
    /// The node is restarting itself.
    Restarting,
    /// A firmware update is under way.
    Updating,
    /// An update while the program runs.
    Scanning,
    /// The stored I/O list cannot run here.
    MapUnusable,
    /// The start budget is spent for now.
    TooSoon,
    /// Nothing to run.
    NoProgram,
}

/// What a [`Step::Write`] writes: a frame with the stored program and list,
/// or with the new program, the new list, or both, of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Stored,
    Deploy(Ticket),
    Map(Ticket),
    DeployMap(Ticket),
}

/// What the firmware does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Zero the outputs and the shares now, and begin the zeros' wait.
    Zero,
    /// Wait until the zeros went out ([`crate::zeros::Zeros::over`]).
    AwaitZeros,
    /// Compile the request's program (against its list, for a
    /// [`Ask::DeployMap`]).
    Compile(Ticket),
    /// Load the stored program again, stopped.
    Restore,
    /// Write a frame with this flag, then read both slots back.
    Write { what: What, stopped: bool },
    /// Start the loaded program (`reset`: from cold, flags cleared).
    Start { reset: bool },
    /// Write the request's settings, or select its new image.
    Change(Ticket),
    /// Fetch the request's image ([`Sequence::fetched`] reports it); other
    /// steps go on meanwhile.
    Fetch(Ticket),
    /// Send the reply and give it a moment to leave.
    Flush,
    /// Reset the chip.
    Reset,
}

/// How a compile went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compiled {
    Fits,
    /// It compiles but is too big to keep on flash.
    TooBig,
    /// It does not compile; `restored`: the program before it is loaded
    /// again.
    Refused {
        restored: bool,
    },
}

/// How a step went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    Zeros,
    Compiled(Compiled),
    Restored { loaded: bool, kept: bool },
    Wrote(OnFlash),
    Changed(bool),
    Flushed,
}

/// What a request came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Stopped; `saved`: flash says so.
    Stopped {
        saved: bool,
    },
    /// Started; `kept`: it is the stored program.
    Running {
        kept: bool,
    },
    /// Started, and faulted since.
    Faulted,
    /// Not done: flash could not be written. `stopped_saved`: flash says
    /// stopped.
    NotSaved {
        stopped_saved: bool,
    },
    /// A Stop came first: not done, and it never will be.
    Cancelled,
    /// The program does not compile; nothing changed.
    DeployRefused,
    /// Saved; the node restarts now and comes back stopped.
    Restarting,
    UpdateFailed,
}

/// Where a request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Not begun.
    New,
    /// A write of the stored record is out or due, `want` the flag.
    Flag {
        want: bool,
        tries: u8,
    },
    /// After a failed start: "stopped" is written back.
    Back,
    /// A refused deploy left nothing loaded: "stopped" is written down.
    Unloaded,
    Compile,
    /// The compiled program is loaded; zeros next.
    Zero,
    Zeros,
    /// The request's frame.
    Frame {
        tries: u8,
    },
    /// "stopped" for a program that cannot be kept.
    Unkept {
        tries: u8,
    },
    Start {
        reset: bool,
    },
    /// The old program is loaded again, then `then`.
    Restore {
        then: Answer,
    },
    /// Waiting for the fetch.
    Fetching,
    Change,
    Flush,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // each flag is a separate fact the steps read
struct Job {
    ticket: Ticket,
    ask: Ask,
    phase: Phase,
    /// The compile replaced the loaded program.
    compiled: bool,
    /// It compiled but cannot be kept.
    too_big: bool,
    /// The program was stopped when the deploy began.
    was_stopped: bool,
    /// The request has its answer already (a save's `Restarting`, before
    /// its last write).
    answered: bool,
}

/// Whether a kept answer was read. Not part of the state: two sequences
/// that differ only in what was read are equal.
#[derive(Debug, Clone, Default)]
struct Seen(Cell<bool>);

impl PartialEq for Seen {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Seen {}

/// A request's answer, kept for its reply.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    ticket: Ticket,
    answer: Answer,
    /// A start: the fault count when it started ([`Answer::Faulted`]).
    start: Option<u32>,
    /// When it was answered, by the latest clock [`Sequence::ask`] had.
    at_ms: u64,
    read: Seen,
}

/// The step given and not yet done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Out {
    /// A Stop's or a fault's.
    Pass,
    Job,
    /// Boot's "stopped".
    Boot,
    /// The wait after a zero.
    Wait,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pass {
    tickets: Vec<Ticket>,
    /// The zeros were waited for.
    waited: bool,
    tries: u8,
}

/// The step machine.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // each flag is a separate fact the steps read
pub struct Sequence {
    run: RunState,
    why: Why,
    loaded: bool,
    map_ok: bool,
    next_ticket: u32,
    zero_due: bool,
    /// A zero was given and its wait was not: every other step waits.
    wait_due: bool,
    out: Option<Out>,
    stops: Vec<Ticket>,
    fault_due: bool,
    pass: Option<Pass>,
    job: Option<Job>,
    answers: Vec<Kept>,
    /// Faults so far, and the count at each start.
    faults: u32,
    /// The latest clock [`Sequence::ask`] was given.
    now_ms: u64,
    tokens: u32,
    refilled_ms: Option<u64>,
    boot_write: u8,
    fetched: Option<bool>,
    reset: bool,
    /// Neither program slot reads ([`Found::Bad`]): nothing on flash can
    /// be composed into a frame, so nothing is written over the slots
    /// until a deploy brings a program to write.
    unreadable: bool,
}

impl Sequence {
    /// The node as it booted: stopped. `found` is what the slots say after
    /// boot's early write.
    #[must_use]
    pub fn boot(found: &Found, boot: Boot) -> Self {
        let run = runstate::at_boot(found, boot);
        let loaded = boot.loads && found.stored().is_some_and(|s| !s.source.trim().is_empty());
        Self {
            run,
            why: runstate::why_at_boot(found, boot),
            loaded,
            map_ok: boot.map_ok,
            next_ticket: 0,
            zero_due: false,
            wait_due: false,
            out: None,
            stops: Vec::new(),
            fault_due: false,
            pass: None,
            job: None,
            answers: Vec::new(),
            faults: 0,
            now_ms: 0,
            tokens: START_BURST,
            refilled_ms: None,
            boot_write: u8::from(found.stored().is_some() && run.recorded != Some(true)),
            fetched: None,
            reset: false,
            unreadable: matches!(found, Found::Bad),
        }
    }

    /// Neither program slot reads: a Stop is not written down and a
    /// settings save or an update is not done, until a deploy writes a
    /// program again.
    #[must_use]
    pub const fn unreadable(&self) -> bool {
        self.unreadable
    }

    fn ticket(&mut self) -> Ticket {
        self.next_ticket = self.next_ticket.wrapping_add(1);
        Ticket(self.next_ticket)
    }

    fn refill(&mut self, now_ms: u64) {
        let Some(t) = self.refilled_ms else {
            self.refilled_ms = Some(now_ms);
            return;
        };
        let n = now_ms.saturating_sub(t) / START_EVERY_MS;
        if n > 0 {
            let n32 = u32::try_from(n).unwrap_or(u32::MAX);
            self.tokens = self.tokens.saturating_add(n32).min(START_BURST);
            self.refilled_ms = Some(t.saturating_add(n.saturating_mul(START_EVERY_MS)));
        }
    }

    fn restarting(&self) -> bool {
        self.reset
            || self.job.is_some_and(|j| {
                matches!(j.ask, Ask::Save(_) | Ask::DeployMap)
                    || matches!(j.phase, Phase::Flush | Phase::Reset)
            })
    }

    fn held(&self) -> Option<Refused> {
        if self.reset {
            return Some(Refused::Restarting);
        }
        match self.job {
            Some(j) if j.ask == Ask::Update => Some(Refused::Updating),
            Some(_) if self.restarting() => Some(Refused::Restarting),
            Some(_) => Some(Refused::Busy),
            None => None,
        }
    }

    /// Takes a request, or says why not. A Stop is always taken and
    /// stops the program before this returns.
    ///
    /// # Errors
    /// Why a request other than Stop was not taken.
    pub fn ask(&mut self, ask: Ask, now_ms: u64) -> Result<Ticket, Refused> {
        self.refill(now_ms);
        self.now_ms = self.now_ms.max(now_ms);
        match ask {
            Ask::Stop => {
                let t = self.ticket();
                self.stop_now(Why::Asked);
                self.stops.push(t);
                Ok(t)
            }
            Ask::Run | Ask::Restart | Ask::Deploy => {
                if let Some(r) = self.held() {
                    return Err(r);
                }
                if !self.map_ok {
                    return Err(Refused::MapUnusable);
                }
                if ask != Ask::Deploy && !self.loaded {
                    return Err(Refused::NoProgram);
                }
                // Only a start that writes to flash spends the budget, and
                // when it begins: one a Stop cancels first costs nothing.
                if self.tokens == 0 && self.costs(ask) {
                    return Err(Refused::TooSoon);
                }
                Ok(self.take(ask))
            }
            Ask::DeployMap | Ask::Save(_) => match self.held() {
                Some(r) => Err(r),
                None => Ok(self.take(ask)),
            },
            Ask::Update => {
                if let Some(r) = self.held() {
                    return Err(r);
                }
                if self.scans() {
                    return Err(Refused::Scanning);
                }
                Ok(self.take(ask))
            }
        }
    }

    /// The start writes to flash.
    fn costs(&self, ask: Ask) -> bool {
        ask == Ask::Deploy || runstate::next(self.run, runstate::Event::Run).1.is_some()
    }

    fn take(&mut self, ask: Ask) -> Ticket {
        let t = self.ticket();
        // A fetch heard of belongs to the update before.
        self.fetched = None;
        self.job = Some(Job {
            ticket: t,
            ask,
            phase: Phase::New,
            compiled: false,
            too_big: false,
            was_stopped: self.run.stopped,
            answered: false,
        });
        t
    }

    fn stop_now(&mut self, why: Why) {
        if !self.run.stopped || why == Why::Asked || why == Why::Fault {
            self.why = why;
        }
        self.run.stopped = true;
        self.zero_due = true;
        // Nothing under way takes the program back to running.
        if let Some(j) = self.job.as_mut() {
            j.was_stopped = true;
        }
    }

    /// The program faulted: it is stopped, its outputs zeroed, and
    /// "stopped" is written down.
    pub fn fault(&mut self) {
        self.faults = self.faults.wrapping_add(1);
        self.stop_now(Why::Fault);
        self.fault_due = true;
    }

    /// The program scans now.
    #[must_use]
    pub const fn scans(&self) -> bool {
        !self.run.stopped && self.loaded
    }

    /// The state now.
    #[must_use]
    pub const fn state(&self) -> RunState {
        self.run
    }

    /// Why the program is stopped, while it is.
    #[must_use]
    pub const fn stopped(&self) -> Option<Stopped> {
        if self.run.stopped {
            Some(Stopped {
                why: self.why,
                saved: matches!(self.run.recorded, Some(true)),
            })
        } else {
            None
        }
    }

    /// The answer to `ticket`, once there is one. A start that faulted
    /// since is [`Answer::Faulted`].
    #[must_use]
    pub fn answer(&self, ticket: Ticket) -> Option<Answer> {
        let k = self.answers.iter().find(|k| k.ticket == ticket)?;
        k.read.0.set(true);
        if let Answer::Running { .. } = k.answer
            && k.start.is_some_and(|at| at != self.faults)
        {
            return Some(Answer::Faulted);
        }
        Some(k.answer)
    }

    fn answer_with(&mut self, ticket: Ticket, a: Answer) {
        if let Some(j) = self.job.as_mut()
            && j.ticket == ticket
        {
            j.answered = true;
        }
        self.answers.retain(|k| k.ticket != ticket);
        if self.answers.len() >= ANSWERS_KEPT {
            // Full: first one past every reply's wait, then a Stop's (read
            // already first), then one read already that is not a start's
            // (a start's is read again after its first scan), and only
            // then the oldest.
            let now = self.now_ms;
            let first = |f: &dyn Fn(&Kept) -> bool| self.answers.iter().position(f);
            let stop = |k: &Kept| matches!(k.answer, Answer::Stopped { .. });
            let at = first(&|k| now.saturating_sub(k.at_ms) > ANSWER_KEEP_MS)
                .or_else(|| first(&|k| stop(k) && k.read.0.get()))
                .or_else(|| first(&stop))
                .or_else(|| first(&|k| k.read.0.get() && !matches!(k.answer, Answer::Running { .. })))
                .unwrap_or(0);
            self.answers.remove(at);
        }
        self.answers.push(Kept {
            ticket,
            answer: a,
            start: None,
            at_ms: self.now_ms,
            read: Seen::default(),
        });
    }

    /// The fetch of an update ended.
    pub fn fetched(&mut self, ok: bool) {
        // Only the fetch under way: one heard before its step is not this
        // update's.
        if self
            .job
            .is_some_and(|j| j.ask == Ask::Update && j.phase == Phase::Fetching)
        {
            self.fetched = Some(ok);
        }
    }

    fn job_phase(&mut self, phase: Phase) {
        if let Some(j) = self.job.as_mut() {
            j.phase = phase;
        }
    }

    fn end_job(&mut self, a: Answer) {
        if let Some(j) = self.job.take() {
            self.answer_with(j.ticket, a);
        }
        self.fetched = None;
    }

    /// A Stop asked after the request, or a fault, cancels a start or a
    /// deploy that has not started; true when it did something.
    fn cancel(&mut self) -> bool {
        let Some(j) = self.job else { return false };
        let stopped_after = self.fault_due
            || self.stops.iter().any(|t| *t > j.ticket)
            || self
                .pass
                .as_ref()
                .is_some_and(|p| p.tickets.iter().any(|t| *t > j.ticket));
        if !stopped_after {
            return false;
        }
        match (j.ask, j.phase) {
            // "stopped" is being written back already.
            (Ask::Run | Ask::Restart, Phase::Back)
            | (Ask::Deploy, Phase::Unloaded)
            | (Ask::Deploy | Ask::DeployMap, Phase::Restore { .. } | Phase::Flush | Phase::Reset) => false,
            // A start; or a deploy whose frame is on flash (or one copy of
            // it): it stays loaded, stopped, and the Stop writes "stopped"
            // down.
            (Ask::Run | Ask::Restart, _)
            | (Ask::Deploy | Ask::DeployMap, Phase::Start { .. } | Phase::Frame { tries: 2.. }) => {
                self.end_job(Answer::Cancelled);
                true
            }
            (Ask::Deploy | Ask::DeployMap, _) => {
                if j.compiled {
                    self.job_phase(Phase::Restore {
                        then: Answer::Cancelled,
                    });
                    false
                } else {
                    self.end_job(Answer::Cancelled);
                    true
                }
            }
            _ => false,
        }
    }

    /// What to do next, or nothing for now.
    pub fn poll(&mut self) -> Option<Step> {
        loop {
            let step = self.next_step()?;
            if self.unreadable
                && matches!(
                    step,
                    Step::Write {
                        what: What::Stored,
                        ..
                    }
                )
            {
                // The stored record would be composed from nothing and
                // written over slots that may still be read: it is not
                // written, as a write that failed.
                let kept = self.run.kept;
                self.done(Done::Wrote(OnFlash {
                    ok: false,
                    recorded: None,
                    kept,
                }));
                continue;
            }
            return Some(step);
        }
    }

    fn next_step(&mut self) -> Option<Step> {
        if self.reset {
            return None;
        }
        if self.zero_due {
            self.zero_due = false;
            self.wait_due = true;
            return Some(Step::Zero);
        }
        if self.out.is_some() {
            return None;
        }
        if self.wait_due {
            // Nothing is written, changed or started before the zeros
            // reached the devices.
            self.out = Some(Out::Wait);
            return Some(Step::AwaitZeros);
        }
        if self.boot_write > 0 {
            self.out = Some(Out::Boot);
            return Some(Step::Write {
                what: What::Stored,
                stopped: true,
            });
        }
        if !self.stops.is_empty() || self.fault_due || self.pass.is_some() {
            self.cancel();
            if let Some(step) = self.job_restore() {
                return Some(step);
            }
            if let Some(step) = self.pass_step() {
                return Some(step);
            }
        }
        self.job_step()
    }

    /// A cancelled deploy's old program first.
    fn job_restore(&mut self) -> Option<Step> {
        let j = self.job?;
        if let Phase::Restore { .. } = j.phase {
            self.out = Some(Out::Job);
            return Some(Step::Restore);
        }
        None
    }

    fn pass_step(&mut self) -> Option<Step> {
        if self.pass.is_none() {
            let tickets = core::mem::take(&mut self.stops);
            self.fault_due = false;
            self.pass = Some(Pass {
                tickets,
                waited: !self.wait_due,
                tries: 0,
            });
        }
        let p = self.pass.as_mut()?;
        if !p.waited {
            self.out = Some(Out::Pass);
            return Some(Step::AwaitZeros);
        }
        if self.run.recorded != Some(true) && p.tries < 2 {
            p.tries += 1;
            self.out = Some(Out::Pass);
            return Some(Step::Write {
                what: What::Stored,
                stopped: true,
            });
        }
        let p = self.pass.take()?;
        let saved = self.run.recorded == Some(true);
        for t in p.tickets {
            self.answer_with(t, Answer::Stopped { saved });
        }
        // Stops that came meanwhile.
        if !self.stops.is_empty() || self.fault_due {
            return self.pass_step();
        }
        None
    }

    #[allow(clippy::unnecessary_wraps)] // every arm of job_step returns it
    fn give(&mut self, phase: Phase, step: Step) -> Option<Step> {
        self.job_phase(phase);
        self.out = Some(Out::Job);
        Some(step)
    }

    #[allow(clippy::too_many_lines)] // one arm a phase
    fn job_step(&mut self) -> Option<Step> {
        let j = self.job?;
        let t = j.ticket;
        match (j.ask, j.phase) {
            (_, Phase::Restore { .. }) => self.give(j.phase, Step::Restore),
            (Ask::Run | Ask::Restart, Phase::New) => {
                let (_, write) = runstate::next(self.run, runstate::Event::Run);
                if write.is_some() {
                    self.tokens = self.tokens.saturating_sub(1);
                }
                let reset = j.ask == Ask::Restart;
                match write {
                    Some(want) => self.give(
                        Phase::Flag { want, tries: 1 },
                        Step::Write {
                            what: What::Stored,
                            stopped: want,
                        },
                    ),
                    None => self.start(reset),
                }
            }
            (Ask::Deploy | Ask::DeployMap, Phase::New) => {
                if j.ask == Ask::Deploy {
                    self.tokens = self.tokens.saturating_sub(1);
                }
                // The compile takes the program's place in memory.
                self.run.stopped = true;
                self.give(Phase::Compile, Step::Compile(t))
            }
            (Ask::Save(_), Phase::New) | (Ask::Deploy | Ask::DeployMap, Phase::Zero) => {
                self.stop_quietly();
                self.job_phase(Phase::Zeros);
                self.wait_due = true;
                Some(Step::Zero)
            }
            (_, Phase::Zeros) => self.give(Phase::Zeros, Step::AwaitZeros),
            (Ask::Deploy, Phase::Frame { tries }) => self.give(
                Phase::Frame { tries },
                Step::Write {
                    what: What::Deploy(t),
                    stopped: false,
                },
            ),
            (Ask::DeployMap, Phase::Frame { tries }) => self.give(
                Phase::Frame { tries },
                Step::Write {
                    what: What::DeployMap(t),
                    stopped: true,
                },
            ),
            (Ask::Save(Save::Map), Phase::Frame { tries }) => self.give(
                Phase::Frame { tries },
                Step::Write {
                    what: What::Map(t),
                    stopped: true,
                },
            ),
            (_, Phase::Unkept { tries }) => self.give(
                Phase::Unkept { tries },
                Step::Write {
                    what: What::Stored,
                    stopped: true,
                },
            ),
            (_, Phase::Flag { want, tries }) => self.give(
                Phase::Flag { want, tries },
                Step::Write {
                    what: What::Stored,
                    stopped: want,
                },
            ),
            (_, Phase::Back) => self.give(
                Phase::Back,
                Step::Write {
                    what: What::Stored,
                    stopped: true,
                },
            ),
            (_, Phase::Unloaded) => self.give(
                Phase::Unloaded,
                Step::Write {
                    what: What::Stored,
                    stopped: true,
                },
            ),
            (_, Phase::Start { reset }) => self.start(reset),
            (Ask::Update, Phase::New) => {
                self.job_phase(Phase::Fetching);
                Some(Step::Fetch(t))
            }
            (Ask::Update, Phase::Fetching) => match self.fetched {
                None => None,
                Some(false) => {
                    self.end_job(Answer::UpdateFailed);
                    None
                }
                Some(true) => {
                    self.stop_quietly();
                    self.job_phase(Phase::Zeros);
                    self.wait_due = true;
                    Some(Step::Zero)
                }
            },
            (_, Phase::Change) => self.give(Phase::Change, Step::Change(t)),
            (_, Phase::Flush) => self.give(Phase::Flush, Step::Flush),
            (_, Phase::Reset) => {
                if !runstate::may_restart(self.run) {
                    // Never reset on a record that does not say stopped.
                    return self.give(
                        Phase::Flag { want: true, tries: 1 },
                        Step::Write {
                            what: What::Stored,
                            stopped: true,
                        },
                    );
                }
                self.reset = true;
                self.job = None;
                Some(Step::Reset)
            }
            _ => None,
        }
    }

    /// Stopped by the node itself on the way to a save: no new reason.
    fn stop_quietly(&mut self) {
        if !self.run.stopped {
            self.why = Why::Asked;
        }
        self.run.stopped = true;
    }

    fn start(&mut self, reset: bool) -> Option<Step> {
        let j = self.job?;
        self.run.stopped = false;
        let kept = self.run.kept;
        self.end_job(Answer::Running { kept });
        let faults = self.faults;
        if let Some(k) = self.answers.iter_mut().find(|k| k.ticket == j.ticket) {
            k.start = Some(faults);
        }
        Some(Step::Start { reset })
    }

    /// Flash says `f` now; nothing else changes.
    fn wrote(&mut self, f: OnFlash) {
        self.run.recorded = f.recorded;
        self.run.kept = f.kept;
    }

    /// Reports the step [`Sequence::poll`] gave.
    pub fn done(&mut self, done: Done) {
        let Some(out) = self.out.take() else { return };
        match out {
            Out::Boot => {
                if let Done::Wrote(f) = done {
                    self.wrote(f);
                    self.boot_write = if f.ok && f.recorded.is_none() && self.boot_write < 2 {
                        self.boot_write + 1
                    } else {
                        0
                    };
                    if self.boot_write == 2 && self.run.recorded.is_some() {
                        self.boot_write = 0;
                    }
                } else {
                    self.boot_write = 0;
                }
            }
            Out::Pass => match done {
                Done::Zeros => {
                    if let Some(p) = self.pass.as_mut() {
                        p.waited = true;
                    }
                }
                Done::Wrote(f) => {
                    self.wrote(f);
                    if let Some(p) = self.pass.as_mut()
                        && !(f.ok && f.recorded.is_none())
                    {
                        p.tries = 2;
                    }
                }
                _ => {}
            },
            Out::Job => self.job_done(done),
            Out::Wait => {
                if done == Done::Zeros {
                    self.wait_due = false;
                    if let Some(p) = self.pass.as_mut() {
                        p.waited = true;
                    }
                    if self.job.is_some_and(|j| j.phase == Phase::Zeros) {
                        self.job_done(Done::Zeros);
                    }
                } else {
                    self.out = Some(Out::Wait);
                }
            }
        }
    }

    fn after_save(&mut self) -> Phase {
        if runstate::may_restart(self.run) {
            Phase::Flush
        } else {
            Phase::Flag { want: true, tries: 1 }
        }
    }

    #[allow(clippy::too_many_lines)] // one arm a phase
    fn job_done(&mut self, done: Done) {
        let Some(j) = self.job else { return };
        match (j.phase, done) {
            (Phase::Restore { then }, Done::Restored { loaded, kept }) => {
                self.loaded = loaded;
                self.run.kept = kept;
                self.run.stopped = true;
                if !loaded {
                    self.why = Why::NotLoaded;
                }
                self.end_job(then);
            }
            (Phase::Compile, Done::Compiled(c)) => {
                if let Some(job) = self.job.as_mut() {
                    job.compiled = matches!(c, Compiled::Fits | Compiled::TooBig);
                    job.too_big = c == Compiled::TooBig;
                }
                match c {
                    Compiled::Fits => {
                        if j.ask == Ask::Deploy {
                            self.loaded = true;
                        }
                        self.job_phase(Phase::Zero);
                    }
                    Compiled::TooBig if j.ask == Ask::Deploy => {
                        self.loaded = true;
                        self.job_phase(Phase::Zero);
                    }
                    Compiled::TooBig => {
                        // A new list's program that cannot be kept: the old
                        // one is loaded again, stopped.
                        let stopped_saved = self.run.recorded == Some(true);
                        self.stop_now(Why::Asked);
                        self.job_phase(Phase::Restore {
                            then: Answer::NotSaved { stopped_saved },
                        });
                    }
                    Compiled::Refused { restored } => {
                        self.loaded &= restored;
                        if !restored {
                            // Nothing to run: zeroed, and "stopped" written
                            // down before the answer.
                            self.run.kept = false;
                            self.stop_now(Why::NotLoaded);
                            self.why = Why::NotLoaded;
                            if self.run.recorded != Some(true) {
                                self.job_phase(Phase::Unloaded);
                                return;
                            }
                        }
                        if j.ask == Ask::Deploy {
                            // The program before it goes on as it was.
                            self.run.stopped = j.was_stopped;
                        } else {
                            // A list change stops first; a program that
                            // does not compile leaves it stopped (T10).
                            self.stop_now(Why::Asked);
                        }
                        self.end_job(Answer::DeployRefused);
                    }
                }
            }
            (Phase::Zeros, Done::Zeros) => {
                let next = match j.ask {
                    Ask::Deploy if j.too_big => Phase::Unkept { tries: 1 },
                    Ask::Deploy | Ask::DeployMap | Ask::Save(Save::Map) => Phase::Frame { tries: 1 },
                    _ => {
                        if runstate::may_restart(self.run) {
                            Phase::Change
                        } else {
                            Phase::Flag { want: true, tries: 1 }
                        }
                    }
                };
                self.job_phase(next);
            }
            (Phase::Frame { tries }, Done::Wrote(f)) => {
                if f.ok || f.recorded.is_some() {
                    // A request's own frame landed: the slots read again.
                    self.unreadable = false;
                }
                if f.ok && f.recorded.is_none() && tries < 2 {
                    self.run.recorded = None;
                    self.job_phase(Phase::Frame { tries: tries + 1 });
                    return;
                }
                if j.ask == Ask::Deploy {
                    if f.ok && f.recorded == Some(false) {
                        self.run = RunState {
                            stopped: true,
                            recorded: f.recorded,
                            kept: f.kept,
                        };
                        self.job_phase(Phase::Start { reset: true });
                    } else {
                        self.run.recorded = f.recorded;
                        self.run.kept = f.kept;
                        self.job_phase(Phase::Restore {
                            then: Answer::NotSaved {
                                stopped_saved: f.recorded == Some(true),
                            },
                        });
                        if let Some(job) = self.job.as_mut() {
                            job.compiled = true;
                        }
                    }
                    return;
                }
                self.wrote(f);
                if f.ok && f.recorded == Some(true) {
                    self.job_phase(Phase::Flush);
                    self.answer_with(j.ticket, Answer::Restarting);
                } else {
                    let stopped_saved = self.run.recorded == Some(true);
                    if j.ask == Ask::DeployMap {
                        self.job_phase(Phase::Restore {
                            then: Answer::NotSaved { stopped_saved },
                        });
                    } else {
                        self.end_job(Answer::NotSaved { stopped_saved });
                    }
                }
            }
            (Phase::Unkept { tries }, Done::Wrote(f)) => {
                self.wrote(f);
                if f.recorded == Some(true) {
                    self.run.kept = false;
                    self.job_phase(Phase::Start { reset: true });
                } else if f.ok && f.recorded.is_none() && tries < 2 {
                    self.job_phase(Phase::Unkept { tries: tries + 1 });
                } else {
                    self.job_phase(Phase::Restore {
                        then: Answer::NotSaved { stopped_saved: false },
                    });
                }
            }
            (Phase::Flag { want, tries }, Done::Wrote(f)) => {
                self.wrote(f);
                // "running" counts only from a write that says it went.
                if f.recorded == Some(want) && (f.ok || want) {
                    // What the start writes was chosen from the record
                    // before this write; read back, the loaded program may
                    // be the stored one after all, which then has to say
                    // "running" before it scans.
                    let again = match j.ask {
                        Ask::Run | Ask::Restart => runstate::next(self.run, runstate::Event::Run)
                            .1
                            .filter(|w| *w != want),
                        _ => None,
                    };
                    if let Some(w) = again {
                        self.job_phase(Phase::Flag { want: w, tries: 1 });
                        return;
                    }
                    let next = match j.ask {
                        Ask::Run => Phase::Start { reset: false },
                        Ask::Restart => Phase::Start { reset: true },
                        Ask::Save(Save::Other) | Ask::Update => {
                            if j.answered {
                                // Already changed: the write was the last
                                // check before the reset.
                                Phase::Reset
                            } else {
                                Phase::Change
                            }
                        }
                        _ => Phase::Reset,
                    };
                    self.job_phase(next);
                } else if f.ok && f.recorded.is_none() && tries < 2 {
                    self.job_phase(Phase::Flag {
                        want,
                        tries: tries + 1,
                    });
                } else if want {
                    let a = Answer::NotSaved {
                        stopped_saved: self.run.recorded == Some(true),
                    };
                    if j.answered {
                        // Changed and answered, but the last write failed:
                        // no reset on a record that does not say stopped.
                        self.job = None;
                    } else {
                        self.end_job(a);
                    }
                } else {
                    // "running" is not known to be on flash: it does not
                    // start, and "stopped" is written back.
                    self.run.stopped = true;
                    self.why = Why::SaveFailed;
                    self.job_phase(Phase::Back);
                }
            }
            (Phase::Unloaded, Done::Wrote(f)) => {
                self.wrote(f);
                self.end_job(Answer::DeployRefused);
            }
            (Phase::Back, Done::Wrote(f)) => {
                self.wrote(f);
                self.run.stopped = true;
                let stopped_saved = self.run.recorded == Some(true);
                self.end_job(Answer::NotSaved { stopped_saved });
            }
            (Phase::Change, Done::Changed(ok)) => {
                if ok {
                    let a = Answer::Restarting;
                    self.answer_with(j.ticket, a);
                    let next = self.after_save();
                    self.job_phase(next);
                } else {
                    let stopped_saved = self.run.recorded == Some(true);
                    self.end_job(Answer::NotSaved { stopped_saved });
                }
            }
            (Phase::Flush, Done::Flushed) => self.job_phase(Phase::Reset),
            _ => {}
        }
    }
}
