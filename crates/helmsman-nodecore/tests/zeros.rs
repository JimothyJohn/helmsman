//! Which devices were sent the zeros of a Stop, and when the wait for them
//! is over (`helmsman_nodecore::zeros`, design v2). It never says more
//! than is known: a device that answers its writes `Answered`; one that
//! does not (EtherNet/IP over UDP) was `Sent` them. Neither says that what
//! the device drives has stopped.
//!
//! The caller reads `generation()` in the same hold of the lock as it
//! copies the outputs, and gives it back once that copy has gone out: a
//! write that was already on its way carries the outputs from before.

use helmsman_nodecore::zeros::{Kind, Took, WAIT_MS, Zeros};
use proptest::prelude::*;

const KINDS: [Kind; 3] = [Kind::NoOutputs, Kind::Answers, Kind::Silent];

#[test]
fn each_kind_of_device_says_what_is_known_and_no_more() {
    const { assert!(WAIT_MS >= 200 && WAIT_MS <= 2000) };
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
}
