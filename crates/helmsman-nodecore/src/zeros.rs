//! Letting the zeros of a Stop reach the devices before anything is
//! written to flash or the node restarts (v2's order on Stop).
//!
//! A Stop zeroes the outputs at once; each device link then sends them in
//! its own time. [`Zeros`] counts which links have sent the zeroed image
//! (a generation number taken in the same lock hold as the output copy,
//! so a write already in flight with older outputs does not count), and
//! [`Zeros::over`] says when the wait is done: every device that can be
//! reached has had them, or [`WAIT_MS`] went by. [`Zeros::report`] says
//! for each device what is known, never more: an answered write, a packet
//! sent with no answer to it, nothing sent, or a link that is down.
//!
//! [`Round`] orders one Modbus round of a device so that, once outputs
//! were zeroed, its writes go before its reads.

use alloc::vec;
use alloc::vec::Vec;

/// The longest the node waits for the zeros to go out before it writes
/// flash or restarts anyway. Long enough for a Modbus write already in
/// flight (up to 200 ms) and one more round; short beside a person
/// waiting for the reply to a Stop.
pub const WAIT_MS: u64 = 500;

/// How a device takes its outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The map gives it no outputs: nothing to send.
    NoOutputs,
    /// A write it answers (Modbus TCP).
    Answers,
    /// A packet with no answer (EtherNet/IP I/O, PROFINET).
    Silent,
}

/// What became of the zeros for one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// The device answered the write of the zeroed outputs.
    Answered,
    /// The zeroed outputs went out; the protocol has no answer to them.
    Sent,
    /// Its link is up but the zeros did not go out in time.
    NotSent,
    /// Its link is down: not waited for.
    LinkDown,
    /// It has no outputs.
    NoOutputs,
}

impl Took {
    /// The word for it in a reply.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Sent => "sent",
            Self::NotSent => "not_sent",
            Self::LinkDown => "link_down",
            Self::NoOutputs => "no_outputs",
        }
    }
}

/// The zeros' progress to every device of the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zeros {
    kinds: Vec<Kind>,
    up: Vec<bool>,
    /// The newest generation each device's outputs went out with.
    went: Vec<u32>,
    generation: u32,
    since_ms: Option<u64>,
}

impl Zeros {
    /// One entry a device, in map order; every link counts as up until
    /// [`Zeros::link`] says otherwise.
    #[must_use]
    pub fn new(kinds: &[Kind]) -> Self {
        Self {
            kinds: kinds.to_vec(),
            up: vec![true; kinds.len()],
            went: vec![0; kinds.len()],
            generation: 0,
            since_ms: None,
        }
    }

    /// The outputs were zeroed at `now_ms`: every device owes them.
    pub fn begin(&mut self, now_ms: u64) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.since_ms = Some(now_ms);
    }

    fn settled(&self, k: usize) -> bool {
        self.kinds[k] == Kind::NoOutputs || !self.up[k] || self.has(k)
    }

    fn has(&self, k: usize) -> bool {
        self.went[k] >= self.generation
    }

    /// The wait is over: every device has had the zeros or cannot be
    /// reached, or [`WAIT_MS`] went by since [`Zeros::begin`].
    #[must_use]
    pub fn over(&self, now_ms: u64) -> bool {
        match self.since_ms {
            None => true,
            Some(t) => now_ms.saturating_sub(t) >= WAIT_MS || (0..self.kinds.len()).all(|k| self.settled(k)),
        }
    }

    /// What is known for each device, in map order.
    #[must_use]
    pub fn report(&self) -> Vec<Took> {
        (0..self.kinds.len())
            .map(|k| match self.kinds[k] {
                Kind::NoOutputs => Took::NoOutputs,
                _ if self.since_ms.is_some() && self.has(k) => match self.kinds[k] {
                    Kind::Answers => Took::Answered,
                    _ => Took::Sent,
                },
                _ if !self.up[k] => Took::LinkDown,
                _ => Took::NotSent,
            })
            .collect()
    }

    /// The generation of the outputs now; a link reads it in the same
    /// lock hold as it copies the outputs, and reports it to
    /// [`Zeros::went`] once they went.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Device `k`'s outputs of generation `generation` went out (answered
    /// for [`Kind::Answers`], sent for [`Kind::Silent`]).
    pub fn went(&mut self, k: usize, generation: u32) {
        if let Some(w) = self.went.get_mut(k)
            && generation > *w
        {
            *w = generation;
        }
    }

    /// Device `k`'s link came up or went down.
    pub fn link(&mut self, k: usize, up: bool) {
        if let Some(u) = self.up.get_mut(k) {
            *u = up;
        }
    }

    /// Device `k` owes the zeroed outputs: its link sends now, whatever its
    /// period.
    #[must_use]
    pub fn due(&self, k: usize) -> bool {
        k < self.kinds.len() && self.kinds[k] != Kind::NoOutputs && !self.has(k)
    }
}

/// One request of a Modbus round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The plan's write `n`.
    Write(usize),
    /// The plan's read `n`.
    Read(usize),
}

/// One Modbus round of a device: its writes, then its reads; once the
/// outputs change under writes already made (a zero during the round),
/// all the writes go again, with the zeros, before any read that is left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    writes: usize,
    reads: usize,
    wrote: usize,
    read: usize,
    /// The generation the writes made so far carry.
    carries: Option<u32>,
}

impl Round {
    #[must_use]
    pub const fn new(writes: usize, reads: usize) -> Self {
        Self {
            writes,
            reads,
            wrote: 0,
            read: 0,
            carries: None,
        }
    }

    /// The next request, given the outputs' generation now (read in the
    /// same lock hold as the outputs the write will copy); `None` once the
    /// round is done.
    pub fn next(&mut self, generation: u32) -> Option<Request> {
        if self.carries.is_some_and(|c| c != generation) {
            // Outputs changed under writes already made: make them all again.
            self.wrote = 0;
            self.carries = None;
        }
        if self.wrote < self.writes {
            let n = self.wrote;
            self.wrote += 1;
            self.carries = Some(generation);
            return Some(Request::Write(n));
        }
        if self.read < self.reads {
            let n = self.read;
            self.read += 1;
            return Some(Request::Read(n));
        }
        None
    }

    /// The generation every write of the round carried, once they all
    /// went; `None` before, or for a round with no writes.
    #[must_use]
    pub fn written(&self) -> Option<u32> {
        if self.writes > 0 && self.wrote >= self.writes {
            self.carries
        } else {
            None
        }
    }
}
