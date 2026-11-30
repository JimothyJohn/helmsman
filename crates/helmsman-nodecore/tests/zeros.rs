//! Which devices were sent the zeros of a Stop, and when the wait for them
//! is over (`helmsman_nodecore::zeros`, design v2). It never says more
//! than is known: a device that answers its writes `Answered`; one that
//! does not (EtherNet/IP over UDP) was `Sent` them. Neither says that what
//! the device drives has stopped.
//!
//! A device task asks `due` each time round, and sends at once while it is
//! (rule T6). A Modbus task makes its requests as a `Round` gives them,
//! taking a new copy of the outputs, and `generation()` with it, for each
//! write; a request that fails ends the round. `written()` is asked once
//! the last request given was answered, and what it says goes to `went`.
//!
//! The caller reads `generation()` in the same hold of the lock as it
//! copies the outputs, and gives it back once that copy has gone out: a
//! write that was already on its way carries the outputs from before.

use helmsman_nodecore::zeros::{Kind, Request, Round, Took, WAIT_MS, Zeros};
use proptest::prelude::*;

const KINDS: [Kind; 3] = [Kind::NoOutputs, Kind::Answers, Kind::Silent];

#[test]
fn each_kind_of_device_says_what_is_known_and_no_more() {
    const { assert!(WAIT_MS == 500) };
    let mut z = Zeros::new(&KINDS);
    z.begin(1000);
    assert!(!z.over(1000));
    assert_eq!(z.report(), [Took::NoOutputs, Took::NotSent, Took::NotSent]);
    let g = z.generation();
    z.went(1, g);
    assert!(!z.over(1001));
    z.went(2, g);
    assert!(z.over(1001));
    assert_eq!(z.report(), [Took::NoOutputs, Took::Answered, Took::Sent]);
}

#[test]
fn a_write_already_on_its_way_does_not_count() {
    let mut z = Zeros::new(&[Kind::Answers, Kind::Silent]);
    let before = z.generation();
    z.begin(0);
    assert_ne!(z.generation(), before);
    z.went(0, before);
    z.went(1, before);
    assert_eq!(z.report(), [Took::NotSent, Took::NotSent]);
    assert!(!z.over(0));
    // Nor does one from an earlier Stop.
    let first = z.generation();
    z.went(0, first);
    z.begin(5);
    z.went(1, first);
    assert_eq!(z.report(), [Took::NotSent, Took::NotSent]);
}

#[test]
fn the_wait_ends_at_its_bound_and_a_link_that_is_down_ends_it_sooner() {
    let mut z = Zeros::new(&[Kind::Answers]);
    z.begin(100);
    assert!(!z.over(100 + WAIT_MS - 1));
    assert!(z.over(100 + WAIT_MS));
    assert_eq!(z.report(), [Took::NotSent]);

    // Down before the Stop or after it.
    for before in [true, false] {
        let mut z = Zeros::new(&[Kind::Answers, Kind::Silent]);
        if before {
            z.link(0, false);
        }
        z.begin(100);
        z.link(0, false);
        assert_eq!(z.report(), [Took::LinkDown, Took::NotSent]);
        assert!(!z.over(100), "the other device is still waited for");
        z.went(1, z.generation());
        assert!(z.over(100));
        // Back up, and not sent yet: that is what is known.
        z.link(0, true);
        assert_eq!(z.report(), [Took::NotSent, Took::Sent]);
        z.went(0, z.generation());
        z.link(0, false);
        assert_eq!(z.report()[0], Took::Answered, "it did take them");
    }
}

#[test]
fn a_node_with_nothing_to_send_to_waits_for_nothing() {
    for kinds in [&[][..], &[Kind::NoOutputs; 3]] {
        let mut z = Zeros::new(kinds);
        z.begin(7);
        assert!(z.over(7));
        assert_eq!(z.report(), vec![Took::NoOutputs; kinds.len()]);
    }
}

/// A device is due from the zero until it was sent that zero's outputs,
/// whenever its cycle would send next (an EtherNet/IP RPI can be an hour)
/// and whether or not its link is up.
#[test]
fn a_device_is_due_at_once_after_a_zero_and_until_it_was_sent_it() {
    let mut z = Zeros::new(&KINDS);
    assert_eq!([z.due(0), z.due(1), z.due(2)], [false; 3], "no zero yet");
    let before = z.generation();
    z.begin(0);
    for now in [0, WAIT_MS, 3_600_000] {
        assert!(z.over(now) || now < WAIT_MS);
        assert_eq!([z.due(0), z.due(1), z.due(2)], [false, true, true]);
    }
    z.went(1, before);
    assert!(z.due(1), "what was already on its way does not count");
    z.link(2, false);
    assert!(z.due(2), "and at once when it is back");
    z.went(1, z.generation());
    z.went(2, z.generation());
    assert_eq!([z.due(1), z.due(2)], [false; 2]);
    z.begin(1);
    assert_eq!([z.due(1), z.due(2)], [true; 2], "each zero is new");
    assert!(!z.due(99));
}

/// One Modbus round: its writes, then its reads. After a zero the very
/// next request is the first write, also in the middle of the reads, and
/// the round has sent the zeros once every write carried them.
#[test]
fn a_zero_puts_every_write_before_the_next_read() {
    let all = |round: &mut Round, g| -> Vec<Request> { std::iter::from_fn(|| round.next(g)).collect() };
    let (w, r) = (Request::Write, Request::Read);
    let mut round = Round::new(2, 3);
    assert_eq!(all(&mut round, 7), [w(0), w(1), r(0), r(1), r(2)]);
    assert_eq!(round.written(), Some(7));

    // In the middle of the reads: all the writes, and then the other reads.
    let mut round = Round::new(2, 3);
    for _ in 0..3 {
        round.next(7);
    }
    assert_eq!(all(&mut round, 8), [w(0), w(1), r(1), r(2)]);
    assert_eq!(round.written(), Some(8));

    // Between two writes: the first carried the outputs from before.
    let mut round = Round::new(2, 1);
    assert_eq!(round.next(7), Some(w(0)));
    assert_eq!(round.written(), None);
    assert_eq!(all(&mut round, 8), [w(0), w(1), r(0)]);
    assert_eq!(round.written(), Some(8));

    // Nothing to write is never said to have been sent.
    let mut round = Round::new(0, 2);
    assert_eq!(all(&mut round, 7), [r(0), r(1)]);
    assert_eq!(round.written(), None);
    assert_eq!(Round::new(0, 0).next(1), None);
}

proptest! {
    /// Nothing is claimed for a device that was not sent this Stop's zeros,
    /// a device that does not answer is never `Answered`, and the wait is
    /// over in time whatever happens.
    #[test]
    fn nothing_is_claimed_that_did_not_happen(
        kinds in proptest::collection::vec(proptest::sample::select(KINDS.to_vec()), 0..16),
        events in proptest::collection::vec((0..4u8, 0..20usize, 0..3u32), 0..80),
    ) {
        let mut z = Zeros::new(&kinds);
        let mut old = vec![z.generation()];
        let mut sent = vec![false; kinds.len()];
        let mut now = 0;
        z.begin(now);
        for (what, k, back) in events {
            match what {
                0 => {
                    now += 1;
                    old.push(z.generation());
                    z.begin(now);
                    sent.fill(false);
                }
                // A device past the list is nothing, not a panic.
                1 => {
                    z.went(k, z.generation());
                    if let Some(s) = sent.get_mut(k) { *s = true; }
                }
                2 => z.went(k, old[old.len() - 1 - back as usize % old.len()]),
                _ => z.link(k, back > 0),
            }
            let report = z.report();
            prop_assert_eq!(report.len(), kinds.len());
            for (k, took) in report.iter().enumerate() {
                let claims = matches!(took, Took::Answered | Took::Sent);
                prop_assert_eq!(claims, sent[k] && kinds[k] != Kind::NoOutputs, "{}: {:?}", k, took);
                prop_assert!(*took != Took::Answered || kinds[k] == Kind::Answers);
                prop_assert_eq!(*took == Took::NoOutputs, kinds[k] == Kind::NoOutputs);
            }
            prop_assert!(z.over(now + WAIT_MS));
        }
    }

    /// Zeros at any requests of a round: no read comes between a zero and
    /// the last write that carries it, every read is made once, and what
    /// is said to be written was, by every write.
    #[test]
    fn no_read_comes_between_a_zero_and_its_writes(
        writes in 0..4usize, reads in 0..5usize,
        zeros in proptest::collection::vec(any::<bool>(), 0..30),
    ) {
        let mut round = Round::new(writes, reads);
        let (mut g, mut carried, mut read) = (1u32, vec![0u32; writes], Vec::new());
        for k in 0..200 {
            g += u32::from(zeros.get(k).copied().unwrap_or(false));
            match round.next(g) {
                None => break,
                Some(Request::Write(w)) => carried[w] = g,
                Some(Request::Read(r)) => {
                    prop_assert!(carried.iter().all(|c| *c == g), "{:?} at {}", carried, g);
                    read.push(r);
                }
            }
            let whole = writes > 0 && carried.iter().all(|c| *c == carried[0] && *c > 0);
            if let Some(said) = round.written() {
                prop_assert!(whole && carried[0] == said, "{:?}, said {}", carried, said);
            }
        }
        prop_assert_eq!(read, (0..reads).collect::<Vec<_>>());
        prop_assert_eq!(round.written().is_some(), writes > 0);
    }
}
