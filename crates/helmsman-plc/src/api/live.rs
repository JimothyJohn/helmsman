//! What the scheduler hands the API: a published [`View`] of the box,
//! replaced once every [`Publisher::every`] on average (a fixed grid).
//!
//! The scan thread owns the [`Runtime`] and locks the [`SignalTable`] for
//! its tick; the API must never make it wait. So the API never touches
//! either. The scan thread builds a [`View`] (a copy of every signal's
//! value, each module's status and stats, the output image) and offers it
//! with a `try_lock`: if an API thread happens to be holding the slot at
//! that instant (only ever long enough to clone an `Arc`), the view is
//! dropped and the next one is published instead. API threads read the
//! newest view by cloning its `Arc`, then serialize and write at the
//! client's pace with no lock held.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, TryLockError};
use std::time::Duration;

use helmsman_io::Value;

use crate::signals::SignalTable;
use crate::{Runtime, Stats, Status, Timing};

/// One module's state at publication.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModuleLive {
    pub status: Status,
    pub stats: Stats,
    /// Scan load over the newest scans ([`Runtime::timing`]).
    pub timing: Timing,
    /// How long before this publication the module last overran; `None`:
    /// never.
    pub overrun_ago: Option<Duration>,
}

/// The box as the scheduler last published it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// Counts publications; 0 is the empty view before the first.
    pub seq: u64,
    /// The scheduler's clock at publication (time since it started).
    pub at: Duration,
    /// Per signal, in table order: what a module reading it would see
    /// ([`SignalTable::value`]); for outputs, the command.
    pub signals: Vec<Option<Value>>,
    /// Per signal, in table order: the last point error its link hit
    /// ([`SignalTable::point_error`]), if one stands.
    pub errors: Vec<Option<String>>,
    /// Per module, in scan order ([`Runtime::names`]).
    pub modules: Vec<ModuleLive>,
    /// The output image (`%Q`, assembly 100).
    pub outputs: Vec<u8>,
}

/// The slot views are published into.
#[derive(Debug, Default)]
pub struct Live {
    slot: Mutex<Arc<View>>,
    /// The newest published `seq`, for [`Live::wait_newer`].
    published: AtomicU64,
    /// Held by a waiting reader only; the scan thread never waits on it.
    wake: Mutex<()>,
    bell: Condvar,
}

impl Live {
    /// The newest view (the empty one before the first publication).
    #[must_use]
    pub fn view(&self) -> Arc<View> {
        Arc::clone(&self.slot.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Scheduler side: replaces the view unless a reader holds the slot
    /// right now. Never blocks. Returns whether it was published.
    pub fn offer(&self, view: Arc<View>) -> bool {
        let seq = view.seq;
        let put = match self.slot.try_lock() {
            Ok(mut slot) => {
                *slot = view;
                true
            }
            Err(TryLockError::Poisoned(p)) => {
                *p.into_inner() = view;
                true
            }
            Err(TryLockError::WouldBlock) => false,
        };
        if put {
            // A notify and nothing more: no wait, no blocking lock. The
            // `try_lock` only orders this after a reader that is between
            // checking and sleeping; if one holds it, that reader wakes
            // by its own timeout instead.
            self.published.store(seq, Ordering::Release);
            drop(self.wake.try_lock());
            self.bell.notify_all();
        }
        put
    }

    /// API side: the newest view once its `seq` passes `seen`, or after
    /// `timeout`, whichever is first. Never touches the slot the scan
    /// publishes into while it waits.
    #[must_use]
    pub fn wait_newer(&self, seen: u64, timeout: Duration) -> Arc<View> {
        if self.published.load(Ordering::Acquire) <= seen {
            let guard = self.wake.lock().unwrap_or_else(PoisonError::into_inner);
            drop(
                self.bell
                    .wait_timeout_while(guard, timeout, |()| {
                        self.published.load(Ordering::Acquire) <= seen
                    })
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
        self.view()
    }
}

/// Scheduler side: builds and offers a view each `every` on a fixed grid
/// (a late one shortens the next gap; a stall restarts the grid, no burst).
#[derive(Debug)]
pub struct Publisher {
    live: Arc<Live>,
    pub every: Duration,
    /// When the next view is due: on a fixed grid `every` apart, so a scan
    /// that wakes late (a loaded machine) shortens the next gap instead of
    /// pushing every later view back.
    next: Option<Duration>,
    seq: u64,
}

impl Publisher {
    #[must_use]
    pub const fn new(live: Arc<Live>, every: Duration) -> Self {
        Self {
            live,
            every,
            next: None,
            seq: 0,
        }
    }

    /// Whether a view is due at `now`.
    #[must_use]
    pub fn due(&self, now: Duration) -> bool {
        self.next.is_none_or(|n| now >= n)
    }

    /// Publishes a view of `rt` and `table` if one is due at `now`.
    /// Called on the scan thread with the table already locked; costs one
    /// copy of the signal values and the output image.
    pub fn publish(&mut self, now: Duration, rt: &Runtime, table: &SignalTable) {
        if !self.due(now) {
            return;
        }
        // Taken only once the view is in: a refused offer (a reader held
        // the slot) is retried on the next scan under the same number, so
        // a stream never sees a gap that stands for nothing.
        let seq = self.seq + 1;
        let view = View {
            seq,
            at: now,
            signals: (0..table.len()).map(|i| table.value(i)).collect(),
            errors: (0..table.len())
                .map(|i| table.point_error(i).map(str::to_string))
                .collect(),
            modules: rt
                .names()
                .map(|n| {
                    let timing = rt.timing(n).unwrap_or_default();
                    ModuleLive {
                        status: rt.status(n).unwrap_or(Status::Held),
                        stats: rt.stats(n).unwrap_or_default(),
                        overrun_ago: timing.last_overrun.map(|t| now.saturating_sub(t)),
                        timing,
                    }
                })
                .collect(),
            outputs: rt.outputs().to_vec(),
        };
        if self.live.offer(Arc::new(view)) {
            self.seq = seq;
            // A whole period behind (a long stall): start the grid again
            // from now, rather than sending the missed views back to back.
            self.next = Some(match self.next {
                Some(n) if n + self.every > now => n + self.every,
                _ => now + self.every,
            });
        }
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
