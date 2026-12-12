//! The one owner of what a node sends (`helmsman_nodecore::outputs`, rule
//! S1): after a zero nothing that was in the outputs before comes back.
//!
//! `Outputs` sits under the lock, with the share bank in it. A scan is
//! `begin`, the program on its own image, then `publish`, or `zero` when
//! it faulted. `begin` clears that whole image if there was a zero since
//! the last one, also the part that is not sent (the ESP32 scans 32 bytes
//! and sends 4). `publish` sends nothing of a scan that began before a
//! zero. `load` is a zero that also takes the new program's share masks.
//!
//! `%M` is the program's own memory (rule T4): `begin` clears it too, but
//! only after a `load` or a `restart`. `restart` is for a program that
//! begins again from its initial values, in place of `zero`: a Stop and a
//! fault are a `zero`, and Run goes on from where the program was, with its
//! `%M`. What it keeps in its variables is not held here.

use helmsman_nodecore::iomap::{self, SHARE_BYTES, Share};
use helmsman_nodecore::outputs::{Outputs, Scan};
use proptest::prelude::*;

/// Bytes sent, and in the scan's image.
const SENT: usize = 4;
const IMAGE: usize = 32;
const MEMORY: usize = 64;
type Out = Outputs<SENT>;

/// The scan loop: its own image, and the outputs the devices copy.
struct Node {
    out: Out,
    q: Vec<u8>,
    m: Vec<u8>,
}

impl Node {
    fn new() -> Self {
        Self {
            out: Out::new(Vec::new()),
            q: vec![0; IMAGE],
            m: vec![0; MEMORY],
        }
    }

    /// One scan of a program that sets `bits` of every fourth byte and
    /// leaves the others as they are.
    fn scan(&mut self, bits: u8) -> [u8; SENT] {
        let scan = self.out.begin(&mut self.q, &mut self.m);
        self.q.iter_mut().step_by(4).for_each(|b| *b |= bits);
        assert!(self.out.publish(scan, &self.q, |_| {}));
        self.out.get()
    }

    /// A scan that sets `bits` and then faults.
    fn fault(&mut self, bits: u8) {
        let scan = self.out.begin(&mut self.q, &mut self.m);
        self.q.iter_mut().for_each(|b| *b |= bits);
        let _ = scan; // the scan is abandoned
        self.out.zero();
        assert_eq!(self.out.get(), [0; SENT]);
    }
}

const P1: u8 = 0b1000;
const P2: u8 = 0b0001;

#[test]
fn nothing_an_earlier_program_set_is_sent() {
    // P1 runs, then P2 is deployed.
    let mut n = Node::new();
    assert_eq!(n.scan(P1)[0], P1);
    n.out.load(0, 0);
    assert_eq!(n.out.get(), [0; SENT], "off from the load, before any scan");
    assert_eq!(n.scan(P2)[0], P2);
    assert!(n.q[1..].iter().all(|b| *b & P1 == 0), "{:?}", n.q);

    // P1, Stop, P2 deployed.
    let mut n = Node::new();
    n.scan(P1);
    n.out.zero();
    n.out.load(0, 0);
    assert_eq!(n.scan(P2)[0], P2);

    // A fault, then P2 deployed.
    let mut n = Node::new();
    n.fault(P1);
    n.out.load(0, 0);
    assert_eq!(n.scan(P2)[0], P2);

    // A refused deploy whose program before could not be restored, and
    // P2 deployed after it.
    let mut n = Node::new();
    n.scan(P1);
    n.out.zero();
    assert_eq!(n.out.get(), [0; SENT]);
    n.out.load(0, 0);
    assert_eq!(n.scan(P2)[0], P2);
}

/// A program that sets nothing after its start: whatever is sent after a
/// Run or a Restart was left in the image.
#[test]
fn no_image_from_before_a_stop_a_fault_or_a_restart_is_sent() {
    for restart in [true, false] {
        let mut n = Node::new();
        n.scan(P1);
        n.out.zero(); // a Stop, or a Restart of a running program
        if restart {
            n.out.zero();
        }
        assert_eq!(n.scan(0), [0; SENT]);
        n.fault(P1);
        assert_eq!(n.scan(0), [0; SENT], "Run after a fault");
        assert!(n.q.iter().all(|b| *b == 0), "the part not sent too");
    }
}

#[test]
fn the_image_is_the_programs_own_between_zeros() {
    let mut n = Node::new();
    n.scan(P1);
    assert_eq!(n.scan(0)[0], P1, "what it set stays until it changes it");
    n.q[SENT + 1] = 7;
    n.scan(0);
    assert_eq!(n.q[SENT + 1], 7, "also where nothing is sent");
}

/// On the host stand-in a Stop can come from another thread in the middle
/// of a scan.
#[test]
fn a_scan_that_began_before_a_zero_sends_nothing() {
    let mut n = Node::new();
    let scan: Scan = n.out.begin(&mut n.q, &mut n.m);
    n.q.fill(0xFF);
    n.out.zero();
    let mut called = false;
    assert!(!n.out.publish(scan, &n.q, |_| called = true));
    assert_eq!((n.out.get(), called), ([0; SENT], false), "no shares either");
    assert_eq!(n.scan(0), [0; SENT], "and the next scan starts clean");
}

/// M1 sets a bit of `%M`, and a program that reads it must not see it.
#[test]
fn memory_goes_with_a_new_program_and_a_restart_and_stays_on_a_run() {
    type Event = fn(&mut Out);
    let cases: [(&str, Event, bool); 4] = [
        ("a deploy, or a program put back", |o| o.load(0, 0), false),
        ("a Restart", Out::restart, false),
        ("Run after a Stop or a fault", Out::zero, true),
        ("nothing", |_| {}, true),
    ];
    for (what, event, stays) in cases {
        let mut n = Node::new();
        n.scan(P1);
        n.m.fill(5);
        event(&mut n.out);
        n.scan(0);
        assert_eq!(n.m, vec![if stays { 5 } else { 0 }; MEMORY], "{what}");
        // Once: what the program sets from here on is its own.
        n.m.fill(6);
        n.scan(0);
        assert_eq!(n.m, [6; MEMORY], "{what}");
    }
    // A Stop after a load or a restart, before the first scan, does not
    // bring it back, and a restart is a zero as well.
    for event in [(|o| o.load(0, 0)) as Event, Out::restart] {
        let mut n = Node::new();
        n.scan(P1);
        n.m.fill(5);
        event(&mut n.out);
        assert_eq!(n.out.get(), [0; SENT]);
        n.out.zero();
        assert_eq!(n.scan(0), [0; SENT]);
        assert_eq!((n.m, n.q), (vec![0; MEMORY], vec![0; IMAGE]));
    }
}

/// A scan under way when a restart comes does not count as its first.
#[test]
fn a_restart_in_the_middle_of_a_scan_clears_the_next_one() {
    let mut n = Node::new();
    let scan = n.out.begin(&mut n.q, &mut n.m);
    n.out.restart();
    n.q.fill(1);
    n.m.fill(1);
    let sent = n.out.publish(scan, &n.q, |_| {});
    assert!(!sent);
    n.scan(0);
    assert_eq!((n.m, n.q), (vec![0; MEMORY], vec![0; IMAGE]));
}

fn shares(text: &str) -> Vec<Share> {
    iomap::parse(text).unwrap_or_else(|e| panic!("{e}")).shares
}

/// Share 0 is written by the program, share 1 by another controller, and
/// share 2 cannot be written by one.
const SHARES: &str = "\
share made int hr:0
share wanted int hr:1
share level int ir:0
";

#[test]
fn shared_outputs_are_zeroed_with_the_rest() {
    let list = shares(SHARES);
    let at = |k: usize| usize::from(list[k].at.byte);
    let mut out = Out::new(list.clone());
    out.load(0b010, 0b111);
    let mut q = vec![0; IMAGE];
    let set = |out: &mut Out, q: &mut Vec<u8>| {
        let scan = out.begin(q, &mut [0; MEMORY]);
        assert!(out.publish(scan, q, |bank| {
            bank[at(0)] = 5;
            bank[at(2)] = 6;
        }));
        out.bank.image[at(1)] = 9; // the other controller
        assert_eq!((out.bank.image[at(0)], out.bank.image[at(2)]), (5, 6));
    };
    set(&mut out, &mut q);
    out.zero();
    assert_eq!((out.bank.image[at(0)], out.bank.image[at(2)]), (0, 0));
    assert_eq!(out.bank.image[at(1)], 9, "what it was asked for stays");

    // The same names in a new program: an input where the last one had an
    // output, and an output where it had an input. Neither is passed on.
    set(&mut out, &mut q);
    out.load(0b001, 0b011);
    assert_eq!((out.bank.writable, out.bank.bound), (0b001, 0b011));
    assert_eq!(out.bank.image, [0; SHARE_BYTES], "{:?}", out.bank);

    // An input in both programs keeps what was written to it.
    out.load(0b010, 0b010);
    out.bank.image[at(1)] = 4;
    out.load(0b010, 0b110);
    assert_eq!(out.bank.image[at(1)], 4);
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Scan(u8),
    Fault(u8),
    Zero,
    Load,
    /// A zero in the middle of a scan.
    Overtaken(u8),
}

proptest! {
    /// Every bit that is sent was set by a scan since the last zero, and a
    /// zero is sent at once.
    #[test]
    fn every_bit_sent_was_set_since_the_last_zero(ops in proptest::collection::vec(
        prop_oneof![
            4 => any::<u8>().prop_map(Op::Scan),
            1 => any::<u8>().prop_map(Op::Fault),
            1 => Just(Op::Zero),
            1 => Just(Op::Load),
            1 => any::<u8>().prop_map(Op::Overtaken),
        ], 0..60)) {
        let mut n = Node::new();
        let mut since = 0u8;
        for op in ops {
            match op {
                Op::Scan(bits) => {
                    since |= bits;
                    prop_assert_eq!(n.scan(bits)[0], since);
                    continue;
                }
                Op::Fault(bits) => n.fault(bits),
                Op::Zero => n.out.zero(),
                Op::Load => n.out.load(0, 0),
                Op::Overtaken(bits) => {
                    let scan = n.out.begin(&mut n.q, &mut n.m);
                    n.q.fill(bits);
                    n.out.zero();
                    let sent = n.out.publish(scan, &n.q, |_| {});
                    prop_assert!(!sent);
                }
            }
            since = 0;
            prop_assert_eq!(n.out.get(), [0; SENT], "{:?}", op);
        }
    }
}
