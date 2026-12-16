//! The steps `Sequence::poll` gives, carried out between scans and owning
//! the loaded program: `Runner` of crates/helmsman-node-p4/src/bin/node.rs
//! (754-1172), with the flash store being [`crate::flash::Flash`] and the
//! test tool's hold (`POST /scan`) standing where the P4's store lock or
//! its executor can be busy.

use std::sync::Arc;
use std::time::{Duration, Instant};

use helmsman_iec::{Program, compile};
use helmsman_nodecore::api::State;
use helmsman_nodecore::program as record;
use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::runstate::OnFlash;
use helmsman_nodecore::sequence::{Compiled, Done, Step as Next, Ticket, What};

use crate::bind;
use crate::flash::{Flash, StoreError};
use crate::node::{Boot, Hold, Job, Live, Mode, ModuleLive, Ring, SIZES, Sim, Step, lock};

/// How long a save's reply gets to leave before the node restarts
/// (node.rs:77-78).
pub const FLUSH_WAIT: Duration = Duration::from_secs(1);

/// A step that has to wait (node.rs:754-761).
#[derive(Clone, Copy)]
enum Wait {
    Zeros,
    Flush(Instant),
    Again(Next),
}

pub struct Runner {
    sim: Arc<Sim>,
    boot: Arc<Boot>,
    pub program: Option<Program>,
    pub binds: Vec<bind::Bind>,
    pub share_binds: Vec<bind::ShareBind>,
    waiting: Option<Wait>,
    /// The program loaded before the deploy under way, which a Restore
    /// loads again.
    before: Option<(String, String)>,
    /// The list text stored when this boot loaded its list.
    boot_list: String,
    /// The list save whose first write passed the list-save rule.
    rule_passed: Option<Ticket>,
}

/// What the request with this ticket carries (node.rs:1169-1172).
fn job(live: &Live, t: Ticket) -> Option<Job> {
    live.jobs.iter().find(|(k, _)| *k == t).map(|(_, j)| j.clone())
}

/// The word `GET /scan` says for a slow step.
const fn step_word(step: Next) -> &'static str {
    match step {
        Next::Compile(_) => "compile",
        Next::Restore => "restore",
        Next::Change(_) => "change",
        _ => "write",
    }
}

impl Runner {
    #[must_use]
    pub fn new(sim: Arc<Sim>, boot: Arc<Boot>, boot_list: String) -> Self {
        boot.with(|live| live.boot_list.clone_from(&boot_list));
        Self {
            sim,
            boot,
            program: None,
            binds: Vec::new(),
            share_binds: Vec::new(),
            waiting: None,
            before: None,
            boot_list,
            rule_passed: None,
        }
    }

    #[must_use]
    pub const fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// node.rs:789-795.
    pub fn load(&mut self, p: Program) {
        self.binds = bind::binds_of(&p, &self.boot.map);
        self.share_binds = bind::share_binds_of(&p, &self.boot.map);
        let (writable, bound) = bind::share_masks(&self.share_binds, &self.boot.map.shares);
        self.boot.with(|live| live.out.load(writable, bound));
        self.program = Some(p);
    }

    /// node.rs:797-803.
    fn unload(&mut self) {
        self.program = None;
        self.binds.clear();
        self.share_binds.clear();
    }

    fn done(&self, done: Done) {
        self.boot.with(|live| {
            if let Some(s) = live.steps.as_mut() {
                s.done(done);
            }
        });
    }

    /// Carries out one step; false when there is none to take now
    /// (node.rs:813-890).
    pub fn drive(&mut self) -> bool {
        if !self.boot.is_alive() {
            return false;
        }
        let now = self.boot.node_ms();
        match self.waiting {
            Some(Wait::Zeros) => {
                if !self.boot.with(|live| live.zeros.over(now)) {
                    return false;
                }
                self.waiting = None;
                self.done(Done::Zeros);
                return true;
            }
            Some(Wait::Flush(since)) => {
                if !self.boot.with(|live| live.flushed) && since.elapsed() < FLUSH_WAIT {
                    return false;
                }
                self.waiting = None;
                self.done(Done::Flushed);
                return true;
            }
            Some(Wait::Again(step)) => {
                self.waiting = None;
                self.slow(step);
                return self.waiting.is_none();
            }
            None => {}
        }
        let step = self.boot.with(|live| {
            let step = live.steps.as_mut()?.poll()?;
            match step {
                Next::Zero => {
                    live.out.zero();
                    live.zeros.begin(now);
                    if live.module.state == Some(State::Running) {
                        live.module.state = Some(State::Stopped);
                    }
                }
                Next::Start { reset } => {
                    if reset {
                        live.out.restart();
                    }
                    live.module.state = Some(State::Running);
                }
                Next::Reset => {
                    // `software_reset` in the same lock hold: nothing
                    // happens on this boot after it.
                    eprintln!("restarting, stopped on flash");
                    self.sim.reboot(Cause::Other);
                }
                _ => {}
            }
            Some(step)
        });
        let Some(step) = step else { return false };
        match step {
            Next::Zero | Next::Reset => {}
            Next::AwaitZeros => self.waiting = Some(Wait::Zeros),
            Next::Flush => self.waiting = Some(Wait::Flush(Instant::now())),
            Next::Start { reset } => {
                if reset && let Some(p) = self.program.as_mut() {
                    p.reset();
                }
            }
            // No update is ever taken here (the router answers 404 first).
            Next::Fetch(_) => self.boot.with(|live| {
                if let Some(s) = live.steps.as_mut() {
                    s.fetched(false);
                }
            }),
            Next::Compile(_) | Next::Restore | Next::Write { .. } | Next::Change(_) => self.slow(step),
        }
        true
    }

    /// The steps that take the flash store or the heap (node.rs:892-908).
    /// A `store` hold is the store busy with something else: the step is
    /// tried again next tick. A `step` hold is a slow step on the one
    /// executor: it does not end until the hold is released, and nothing
    /// on the API port happens meanwhile.
    fn slow(&mut self, step: Next) {
        let boot = Arc::clone(&self.boot);
        let mut gate = None;
        match self.sim.hold() {
            Some(Hold::Store) => {
                *lock(&boot.waiting) = Some(step_word(step));
                self.waiting = Some(Wait::Again(step));
                return;
            }
            Some(Hold::Step) => {
                gate = Some(lock(&boot.exec));
                *lock(&boot.waiting) = Some(step_word(step));
                if !self.sim.wait_step_released(&boot) {
                    // The node went down in the middle of the step.
                    return;
                }
            }
            None => {}
        }
        *lock(&boot.waiting) = None;
        let sim = Arc::clone(&self.sim);
        let mut flash = lock(&sim.flash);
        // A boot that ended while this step waited for the store writes
        // nothing: the next boot may already have read the flash, and the
        // P4 runs no step of a boot that is gone.
        if !boot.is_alive() {
            return;
        }
        let done = match step {
            Next::Compile(t) => Done::Compiled(self.compile(t)),
            Next::Restore => self.restore(&flash),
            Next::Write { what, stopped } => Done::Wrote(self.write(&mut flash, what, stopped)),
            Next::Change(t) => Done::Changed(self.change(&mut flash, t)),
            _ => return,
        };
        drop(flash);
        self.done(done);
        drop(gate);
    }

    /// node.rs:910-999 (less the bench's `fresh`).
    fn compile(&mut self, t: Ticket) -> Compiled {
        let Some(j) = self.boot.with(|live| job(live, t)) else {
            return Compiled::Refused {
                restored: self.program.is_some(),
            };
        };
        let (name, source, map_text, with_map) = match j {
            Job::Deploy { name, source } => {
                let text = self.boot.with(|live| live.io_map.clone());
                (name, source, text, false)
            }
            Job::DeployMap { name, source, map } => (name, source, map, true),
            _ => {
                return Compiled::Refused {
                    restored: self.program.is_some(),
                };
            }
        };
        let (old_name, old_source) = self.boot.with(|live| {
            let loaded = live.module.state.is_some();
            (
                live.module.name.clone(),
                if loaded {
                    live.module.source.clone()
                } else {
                    String::new()
                },
            )
        });
        self.before = (!old_source.trim().is_empty()).then(|| (old_name, old_source.clone()));
        self.unload();
        let fits = || {
            if record::fits(&name, &source, &map_text).is_ok() {
                Compiled::Fits
            } else {
                Compiled::TooBig
            }
        };
        match compile(&source, SIZES) {
            Ok(p) if with_map => {
                drop(p);
                fits()
            }
            Ok(p) => {
                self.load(p);
                self.boot.with(|live| {
                    live.module = ModuleLive {
                        name: name.clone(),
                        source: source.clone(),
                        state: Some(State::Stopped),
                        scans: 0,
                        late: 0,
                        over: 0,
                        last_overrun: None,
                        exec: Ring::default(),
                        lateness: Ring::default(),
                        signals: std::mem::take(&mut live.module.signals),
                    };
                });
                fits()
            }
            Err(diags) => {
                let errors: Vec<String> = diags.iter().map(|d| format!("{}: {}", d.pos, d.msg)).collect();
                self.boot.with(|live| {
                    if live.refused.len() >= 4 {
                        live.refused.remove(0);
                    }
                    live.refused.push((t, errors));
                });
                if !old_source.trim().is_empty()
                    && let Ok(p) = compile(&old_source, SIZES)
                {
                    self.load(p);
                }
                Compiled::Refused {
                    restored: self.program.is_some(),
                }
            }
        }
    }

    /// node.rs:1001-1059.
    fn restore(&mut self, flash: &Flash) -> Done {
        self.unload();
        let before = self.before.take();
        let Some((name, source)) = before else {
            self.boot.with(|live| {
                live.module.state = None;
                live.module.name.clear();
                live.module.source.clear();
            });
            return Done::Restored {
                loaded: false,
                kept: false,
            };
        };
        let stored = flash.program().cloned();
        let kept = stored
            .as_ref()
            .is_some_and(|s| s.name == name && s.source == source && s.map == self.boot_list);
        if let Ok(p) = compile(&source, SIZES) {
            self.load(p);
            self.boot.with(|live| {
                live.module.name.clone_from(&name);
                live.module.source.clone_from(&source);
                live.module.state = Some(State::Stopped);
            });
            Done::Restored { loaded: true, kept }
        } else {
            self.boot.with(|live| {
                live.module.state = None;
                live.module.name.clear();
                live.module.source.clear();
            });
            Done::Restored {
                loaded: false,
                kept: false,
            }
        }
    }

    /// The stateless rule for a list save ([`record::list_save_allowed`]):
    /// flash holds the loaded program on the list this boot runs on.
    fn list_save_allowed(&self, stored: Option<&record::Stored>) -> bool {
        self.boot.with(|live| {
            let loaded = (!live.module.source.trim().is_empty())
                .then_some((live.module.name.as_str(), live.module.source.as_str()));
            record::list_save_ok(
                stored,
                loaded,
                &self.boot_list,
                live.map_error.is_some() || live.boot_uncompiled,
            )
        })
    }

    /// node.rs:1061-1132. The save fault of the test tool goes to a list
    /// frame and a deploy-with-list frame, never to a flag or a plain
    /// deploy's frame.
    fn write(&mut self, flash: &mut Flash, what: What, stopped: bool) -> OnFlash {
        let j = match what {
            What::Stored => None,
            What::Deploy(t) | What::Map(t) | What::DeployMap(t) => self.boot.with(|live| job(live, t)),
        };
        let sim = Arc::clone(&self.sim);
        let fault = || sim.save_write_fault();
        // The rule is judged on a request's first write; the same frame
        // written again (its read-back was uncertain) is not judged anew,
        // for flash then holds the list the first write passed.
        let refuse = match what {
            What::Map(t) if self.rule_passed != Some(t) => {
                let ok = self.list_save_allowed(flash.program());
                if ok {
                    self.rule_passed = Some(t);
                }
                !ok
            }
            _ => false,
        };
        let result = match (what, j) {
            (What::Map(_), _) if refuse => Err(StoreError::Flash),
            (What::Stored, _) => flash.write_flag(stopped),
            (What::Deploy(_), Some(Job::Deploy { name, source })) => {
                flash.write_record(&name, &source, &self.boot_list, stopped, || None)
            }
            (What::Map(_), Some(Job::Map(text))) => flash.write_map(&text, stopped, fault),
            (What::DeployMap(_), Some(Job::DeployMap { name, source, map })) => {
                flash.write_record(&name, &source, &map, stopped, fault)
            }
            _ => Err(StoreError::NoPartition),
        };
        if let Err(e) = &result {
            eprintln!("flash: not written ({e})");
        }
        let recorded = flash.reread().recorded();
        let stored = flash
            .program()
            .filter(|p| p.map == self.boot_list)
            .map(|p| (p.name.clone(), p.source.clone()));
        let loaded = self.program.is_some();
        let kept = self.boot.with(|live| {
            loaded
                && stored
                    .as_ref()
                    .is_some_and(|(n, src)| *n == live.module.name && *src == live.module.source)
        });
        OnFlash {
            ok: result.is_ok(),
            recorded,
            kept,
        }
    }

    /// node.rs:1134-1166 (settings only: no update is ever taken here).
    fn change(&self, flash: &mut Flash, t: Ticket) -> bool {
        match self.boot.with(|live| job(live, t)) {
            Some(Job::Settings(settings)) => {
                // A `half` fault is for a frame; the settings record has
                // one copy written here.
                let fault = self
                    .sim
                    .take_fault_if(Step::Save, |m| matches!(m, Mode::Refuse | Mode::RefuseWritten))
                    .and_then(Mode::write_fault);
                let written = flash.write_settings(&settings, fault);
                if let Err(e) = &written {
                    eprintln!("settings: not written ({e})");
                }
                written.is_ok()
            }
            _ => false,
        }
    }
}
