//! The outputs a node sends and the values it shares, held so that
//! nothing an earlier program or an earlier run set is sent after a Stop,
//! a fault, a deploy or a restart (S1, T9, U5).
//!
//! The scan loop calls [`Outputs::begin`] before a scan and
//! [`Outputs::publish`] after it. [`Outputs::zero`] (a Stop, a fault)
//! clears what is sent and the shares the program writes at once; the
//! next scan then starts from a cleared output image, and a scan that
//! began before the zero publishes nothing. [`Outputs::restart`] and
//! [`Outputs::load`] clear the program's flags (`%M`) as well, so a cold
//! start or a new program starts from nothing; [`Outputs::zero`] keeps
//! them, so Run after Stop continues where it left off.

use alloc::vec::Vec;

use crate::iomap::{SHARE_BYTES, Share};
pub use crate::modbus_server::ShareBank as Bank;

/// A scan [`Outputs::begin`] started; [`Outputs::publish`] takes it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scan {
    epoch: u32,
}

/// The sent output bytes (`N` of them) and the share bank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outputs<const N: usize> {
    pub bank: Bank,
    shares: Vec<Share>,
    sent: [u8; N],
    /// Counts zeros, so a scan begun before one is not published.
    epoch: u32,
    clear_q: bool,
    clear_m: bool,
}

impl<const N: usize> Outputs<N> {
    /// Nothing sent yet; `shares` are the map's, in map order.
    #[must_use]
    pub fn new(shares: Vec<Share>) -> Self {
        Self {
            bank: Bank::default(),
            shares,
            sent: [0; N],
            epoch: 0,
            clear_q: true,
            clear_m: true,
        }
    }

    /// Before a scan: clears the program's output image `q` after a zero,
    /// and its flags `m` too after a restart or a load.
    pub fn begin(&mut self, q: &mut [u8], m: &mut [u8]) -> Scan {
        if self.clear_q {
            q.fill(0);
            self.clear_q = false;
        }
        if self.clear_m {
            m.fill(0);
            self.clear_m = false;
        }
        Scan { epoch: self.epoch }
    }

    /// After a scan: `q` becomes what is sent and `shares` writes the
    /// program's shared values into the bank's image. Refused (`false`,
    /// nothing changed) for a scan that began before a zero.
    pub fn publish(&mut self, scan: Scan, q: &[u8], shares: impl FnOnce(&mut [u8])) -> bool {
        if scan.epoch != self.epoch {
            return false;
        }
        let n = q.len().min(N);
        self.sent[..n].copy_from_slice(&q[..n]);
        self.sent[n..].fill(0);
        shares(&mut self.bank.image);
        true
    }

    /// What the links send.
    #[must_use]
    pub const fn get(&self) -> [u8; N] {
        self.sent
    }

    /// Clears what is sent, the share bank but for what another
    /// controller may write (it asked for those values, and they stay),
    /// and the next scan's output image.
    pub fn zero(&mut self) {
        self.keep_only(self.bank.writable);
        self.sent = [0; N];
        self.epoch = self.epoch.wrapping_add(1);
        self.clear_q = true;
    }

    /// Clears the bank but for the bytes of the shares in `bits`.
    fn keep_only(&mut self, bits: u32) {
        let mut keep = [0u8; SHARE_BYTES];
        for (k, s) in self.shares.iter().enumerate() {
            if k >= 32 || bits >> k & 1 == 0 {
                continue;
            }
            let from = usize::from(s.at.byte);
            if let Some(bit) = s.at.bit {
                if let Some(b) = keep.get_mut(from) {
                    *b |= 1u8 << (bit & 7);
                }
            } else {
                let to = (from + usize::from(s.at.bytes)).min(SHARE_BYTES);
                if let Some(dst) = keep.get_mut(from..to) {
                    dst.fill(0xFF);
                }
            }
        }
        for (b, k) in self.bank.image.iter_mut().zip(keep) {
            *b &= k;
        }
    }

    /// A cold start of the same program: [`Outputs::zero`], and the flags.
    pub fn restart(&mut self) {
        self.zero();
        self.clear_m = true;
    }

    /// A program was compiled to run: which shares it lets another
    /// controller write and which it has a variable for. Its first scan
    /// starts from a cleared output image and flags, and a share bank
    /// that keeps only what another controller wrote to a share the old
    /// and the new program both let it write.
    pub fn load(&mut self, writable: u32, bound: u32) {
        let both = self.bank.writable & writable;
        self.bank.writable = writable;
        self.bank.bound = bound;
        self.restart();
        // An input in both programs keeps what was written to it; every
        // other share starts from nothing.
        self.keep_only(both);
    }
}
