//! The node itself: what one boot of the firmware holds (the live state the
//! scan loop, the link tasks and the HTTP server share), the boot, the scan
//! loop and the reboot.
//!
//! Each part says which firmware code it follows. The boot is
//! `crates/helmsman-node-p4/src/bin/node.rs` (`main`, 260-442), the shared
//! state is `state.rs`, the scan loop node.rs:592-751. The order requests
//! are carried out in is not here: it is helmsman-nodecore's `Sequence`,
//! which the firmware drives, driven here by [`crate::runner::Runner`] as
//! the P4's `Runner` does. A reboot is a fresh [`Boot`]: the live state
//! starts over from the [`Flash`], which is also how the firmware's
//! `software_reset` behaves.

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use helmsman_iec::{Image, ImageSizes, Program, compile};
use helmsman_nodecore::api::{self, SignalValue, SignalView, Spread, State, Timing};
use helmsman_nodecore::check::{Check, Verdict, off_subnet};
use helmsman_nodecore::iomap::{self, Dir, IoMap, Share, StoredMap};
use helmsman_nodecore::ioplan::{self, Plan};
use helmsman_nodecore::outputs::Outputs;
use helmsman_nodecore::pace;
use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::runstate;
use helmsman_nodecore::sequence::{Sequence, Ticket};
use helmsman_nodecore::settings::{Net, Settings};
use helmsman_nodecore::writelog::WriteLog;
use helmsman_nodecore::zeros::{Kind, Zeros};

use crate::bind;
use crate::flash::{Flash, SaveFault};
use crate::runner::Runner;

/// Bytes of the process image the I/O tasks move each way (state.rs:25).
pub const IO_BYTES: usize = iomap::IMAGE_BYTES;
/// The image a program is compiled against (node.rs:90-94).
pub const SIZES: ImageSizes = ImageSizes {
    i: IO_BYTES,
    q: IO_BYTES,
    m: 64,
};
/// The scan period (node.rs:76).
pub const SCAN: Duration = Duration::from_millis(10);
/// The report line's period (node.rs:87): the node's link and address are
/// known to `/api/node` from the first one on.
pub const REPORT_EVERY_MS: u64 = 10_000;
/// A Stop on this board is written down before its reply (state.rs:28).
pub const KEEPS_STOP: bool = true;
/// The MAC the stand-in reports (a locally administered one).
pub const MAC: [u8; 6] = [0x02, 0x48, 0x4d, 0x4e, 0x53, 0x01];
/// The board the stand-in reports. The firmware's is "Waveshare
/// ESP32-P4-ETH" (board.rs); nothing in the canvas keys on it.
pub const BOARD: &str = "Skipper stand-in (helmsman-nodesim)";
/// The heap the firmware has (node.rs:66), for the node's report.
pub const HEAP_SIZE: usize = 288 * 1024;
/// The factory block's address (node.rs:69-72), for a node with no list.
const FACTORY_HOST: [u8; 4] = [192, 168, 3, 60];

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

// ---------------------------------------------------------------------
// Shared state (state.rs).

/// Scans the timing numbers cover (state.rs:30).
const WINDOW: usize = 128;

/// A ring of the newest scans' times, µs (state.rs:32-84, copied).
pub struct Ring {
    buf: [u32; WINDOW],
    n: usize,
    at: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            buf: [0; WINDOW],
            n: 0,
            at: 0,
        }
    }
}

impl Ring {
    pub fn push(&mut self, us: u32) {
        self.buf[self.at] = us;
        self.at = (self.at + 1) % WINDOW;
        self.n = (self.n + 1).min(WINDOW);
    }

    #[must_use]
    pub fn spread(&self) -> Option<Spread> {
        if self.n == 0 {
            return None;
        }
        let mut sorted = [0u32; WINDOW];
        sorted[..self.n].copy_from_slice(&self.buf[..self.n]);
        sorted[..self.n].sort_unstable();
        let s = &sorted[..self.n];
        let sum: u64 = s.iter().map(|v| u64::from(*v)).sum();
        #[allow(clippy::cast_precision_loss)]
        Some(Spread {
            min: f64::from(s[0]),
            mean: sum as f64 / self.n as f64,
            max: f64::from(s[self.n - 1]),
            p99: f64::from(s[(self.n * 99 / 100).min(self.n - 1)]),
        })
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.n
    }
}

/// The one module (state.rs:86-99).
#[derive(Default)]
pub struct ModuleLive {
    pub name: String,
    pub source: String,
    pub state: Option<State>,
    pub scans: u64,
    pub late: u64,
    pub over: u64,
    pub last_overrun: Option<Instant>,
    pub exec: Ring,
    pub lateness: Ring,
    pub signals: Vec<SignalView>,
}

/// One device's link (state.rs:101-110).
#[derive(Default)]
pub struct DeviceLive {
    pub name: String,
    pub address: String,
    /// `None` before the first attempt.
    pub up: Option<bool>,
    pub error: Option<String>,
}

/// What a request taken by the [`Sequence`] carries (state.rs:132-150; no
/// firmware update here).
#[derive(Clone)]
pub enum Job {
    Deploy {
        name: String,
        source: String,
    },
    DeployMap {
        name: String,
        source: String,
        map: String,
    },
    Map(String),
    Settings(Settings),
}

/// state.rs:152-200, less the firmware half.
#[allow(clippy::struct_excessive_bools)] // each flag is a separate fact a task reads
pub struct Live {
    pub inputs: [u8; IO_BYTES],
    pub out: Outputs<IO_BYTES>,
    pub module: ModuleLive,
    pub devices: Vec<DeviceLive>,
    pub io_map: String,
    pub shares: Vec<Share>,
    pub seq: u64,
    pub at: Option<Instant>,
    pub steps: Option<Sequence>,
    pub jobs: Vec<(Ticket, Job)>,
    pub stop_names: Vec<(Ticket, Option<String>)>,
    pub refused: Vec<(Ticket, Vec<String>)>,
    /// The list text this boot loaded its list from.
    pub boot_list: String,
    /// This boot could not compile the stored program, so none is loaded.
    pub boot_uncompiled: bool,
    pub zeros: Zeros,
    pub flushed: bool,
    pub map_error: Option<String>,
    pub link_up: bool,
    pub ip: Option<[u8; 4]>,
    pub check: Check,
    pub clock_offset_ms: Option<u64>,
    /// The writes to shared values that came over the API.
    pub writes: WriteLog,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            inputs: [0; IO_BYTES],
            out: Outputs::new(Vec::new()),
            module: ModuleLive::default(),
            devices: Vec::new(),
            io_map: String::new(),
            shares: Vec::new(),
            seq: 0,
            at: None,
            steps: None,
            jobs: Vec::new(),
            stop_names: Vec::new(),
            refused: Vec::new(),
            boot_list: String::new(),
            boot_uncompiled: false,
            zeros: Zeros::new(&[]),
            flushed: false,
            map_error: None,
            link_up: false,
            ip: None,
            check: Check::default(),
            clock_offset_ms: None,
            writes: WriteLog::new(),
        }
    }
}

/// How a device's link stands, for the points on it (state.rs:356-362).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkState {
    pub down: bool,
    pub error: Option<String>,
}

/// state.rs:364-380.
fn link_states(live: &Live) -> Vec<LinkState> {
    live.devices
        .iter()
        .map(|d| LinkState {
            down: d.up == Some(false),
            error: if d.up == Some(false) {
                d.error.clone()
            } else {
                None
            },
        })
        .collect()
}

/// The node's signals (state.rs:382-433, copied).
#[must_use]
pub fn signals_of(
    program: &Program,
    map: &IoMap,
    inputs: &[u8; IO_BYTES],
    outputs: &[u8; IO_BYTES],
    links: &[LinkState],
) -> Vec<SignalView> {
    let mut out: Vec<SignalView> = Vec::with_capacity(map.points.len());
    for dir in [Dir::In, Dir::Out] {
        let image = if dir == Dir::In { inputs } else { outputs };
        for point in map.in_image_order(dir) {
            let link = links.get(point.device).filter(|l| l.down);
            out.push(SignalView {
                name: point.name.clone(),
                dir: if dir == Dir::In { "in" } else { "out" },
                value: ioplan::value_at(image, point),
                quality: if link.is_some() { "stale" } else { "good" },
                point_error: link.and_then(|l| l.error.clone()),
                sim: point.is_sim(),
            });
        }
    }
    let bound = |name: &str| map.points.iter().any(|pt| pt.name.eq_ignore_ascii_case(name));
    out.extend(program.ports().iter().filter(|p| !bound(&p.name)).map(|p| {
        let value = match program.get(&p.name) {
            Some(helmsman_iec::Value::Bool(b)) => Some(SignalValue::Bool(b)),
            Some(helmsman_iec::Value::Int(i)) => Some(SignalValue::Int(i64::try_from(i).unwrap_or(i64::MAX))),
            _ => None,
        };
        SignalView {
            name: p.name.clone(),
            dir: match p.dir {
                helmsman_iec::PortDir::Input => "in",
                helmsman_iec::PortDir::Output => "out",
            },
            value,
            quality: "good",
            point_error: None,
            sim: false,
        }
    }));
    out
}

// ---------------------------------------------------------------------
// The test tool's own state: faults, device answers, holds, the log. All
// of it but the hold survives a reboot.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    Deploy,
    Check,
    Save,
    Control,
    Module,
}

impl Step {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "deploy" => Self::Deploy,
            "check" => Self::Check,
            "save" => Self::Save,
            "control" => Self::Control,
            "module" => Self::Module,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Refuse,
    /// Save only: the write lands and the driver reports an error.
    RefuseWritten,
    /// Save only: the frame lands, the other slot stops reading.
    Half,
    Delay(u64),
    Drop,
}

impl Mode {
    /// The fault a save's own write takes, if this is one.
    #[must_use]
    pub const fn write_fault(self) -> Option<SaveFault> {
        match self {
            Self::Refuse => Some(SaveFault::Refuse),
            Self::RefuseWritten => Some(SaveFault::Written),
            Self::Half => Some(SaveFault::Half),
            Self::Delay(_) | Self::Drop => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Fault {
    pub mode: Mode,
    pub times: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Up,
    Down(Option<String>),
    Hold,
}

/// The error a device answered "down" with when the test gave none.
pub const DEFAULT_DOWN: &str = "connection timed out";

/// `POST /scan`'s hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The flash store is busy: a step that needs it waits.
    Store,
    /// The next slow step does not end until release, and holds the
    /// executor meanwhile.
    Step,
}

impl Hold {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Step => "step",
        }
    }
}

pub struct LogEntry {
    pub method: String,
    pub path: String,
    pub status: Option<u16>,
}

/// One boot of the node.
pub struct Boot {
    pub started: Instant,
    pub alive: AtomicBool,
    pub live: Mutex<Live>,
    /// The executor the scan loop and the HTTP tasks share
    /// (node.rs:238, 536-541): held by the scan loop through a slow step
    /// under a `step` hold, and taken for a moment by an API connection
    /// before each thing it does, so nothing happens on the API port
    /// while a step holds it.
    pub exec: Mutex<()>,
    pub map: IoMap,
    pub plans: Vec<Plan>,
    pub settings: Settings,
    pub conns: Mutex<HashMap<u64, TcpStream>>,
    /// `POST /clock`'s advance of the node's ms clock.
    pub advance_ms: AtomicU64,
    /// The slow step held by `POST /scan`, if one is.
    pub waiting: Mutex<Option<&'static str>>,
    /// This boot's number, from 1 (`GET /state`'s `boots`): carried by
    /// the boot so one reply never pairs a new count with the boot
    /// before it, whose state is still the one served until the new boot
    /// is installed.
    pub number: u64,
}

impl Boot {
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Live) -> R) -> R {
        f(&mut lock(&self.live))
    }

    /// Ms since this boot began.
    #[must_use]
    pub fn uptime_ms(&self) -> u64 {
        ms(self.started.elapsed())
    }

    /// The node's ms clock: what `Sequence::ask` and the zeros' wait read
    /// (embassy's `Instant::now().as_millis()`, server.rs:180, 527;
    /// node.rs:815), moved on by `POST /clock`.
    #[must_use]
    pub fn node_ms(&self) -> u64 {
        self.uptime_ms()
            .saturating_add(self.advance_ms.load(Ordering::SeqCst))
    }

    /// Waits for the executor: nothing on the API port happens while a
    /// held step has it.
    pub fn turn(&self) {
        drop(lock(&self.exec));
    }
}

/// The whole stand-in: what outlives a boot.
pub struct Sim {
    pub reboot_ms: u64,
    pub report_ms: u64,
    pub flash: Mutex<Flash>,
    pub faults: Mutex<HashMap<Step, Fault>>,
    pub answers: Mutex<HashMap<String, Answer>>,
    pub log: Mutex<Vec<LogEntry>>,
    /// Boots started so far: the last boot's `number`.
    pub boots: AtomicU64,
    pub boot: Mutex<Arc<Boot>>,
    pub rebooting: AtomicBool,
    /// Bumped by `DELETE /faults`: a delayed reply that sees it change
    /// answers at once.
    pub released: Mutex<u64>,
    pub release_cv: Condvar,
    pub conn_ids: AtomicU64,
    pub hold: Mutex<Option<Hold>>,
    pub hold_cv: Condvar,
}

impl Sim {
    #[must_use]
    pub fn current(&self) -> Arc<Boot> {
        lock(&self.boot).clone()
    }

    /// Takes the armed fault of `step` for one request, if there is one
    /// and `takes` says this request uses it.
    pub fn take_fault_if(&self, step: Step, takes: impl FnOnce(Mode) -> bool) -> Option<Mode> {
        self.take_fault_at(step, takes).map(|(mode, _)| mode)
    }

    /// As [`Sim::take_fault_if`], with the release count read in the same
    /// hold of the faults: a `DELETE /faults` after this releases the
    /// delay ([`Sim::wait_released`]), however late the request gets to
    /// its wait.
    pub fn take_fault_at(&self, step: Step, takes: impl FnOnce(Mode) -> bool) -> Option<(Mode, u64)> {
        let mut faults = lock(&self.faults);
        let f = faults.get_mut(&step)?;
        let mode = f.mode;
        if !takes(mode) {
            return None;
        }
        f.times -= 1;
        if f.times == 0 {
            faults.remove(&step);
        }
        Some((mode, *lock(&self.released)))
    }

    /// The fault a save's own write takes now, if one is armed.
    pub fn save_write_fault(&self) -> Option<SaveFault> {
        self.take_fault_if(Step::Save, |m| m.write_fault().is_some())
            .and_then(Mode::write_fault)
    }

    /// The answer a device of this name is set to.
    pub fn answer(&self, name: &str) -> Answer {
        let answers = lock(&self.answers);
        answers
            .get(name)
            .or_else(|| {
                answers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            })
            .cloned()
            .unwrap_or(Answer::Up)
    }

    #[must_use]
    pub fn hold(&self) -> Option<Hold> {
        *lock(&self.hold)
    }

    pub fn set_hold(&self, hold: Option<Hold>) {
        *lock(&self.hold) = hold;
        self.hold_cv.notify_all();
    }

    /// `POST /scan`'s hold: false, and nothing set, for a hold asked for
    /// while the node restarts, which could otherwise stop the next boot
    /// inside its boot-time steps. Read under the hold's lock, so a reset
    /// that starts after the check still ends the hold (`reboot`).
    pub fn ask_hold(&self, hold: Option<Hold>) -> bool {
        let mut g = lock(&self.hold);
        if hold.is_some() && self.rebooting.load(Ordering::SeqCst) {
            return false;
        }
        *g = hold;
        drop(g);
        self.hold_cv.notify_all();
        true
    }

    /// Waits while the hold is `step`; false when the boot ended first.
    pub fn wait_step_released(&self, boot: &Boot) -> bool {
        let mut g = lock(&self.hold);
        while *g == Some(Hold::Step) {
            if !boot.is_alive() {
                return false;
            }
            g = self
                .hold_cv
                .wait_timeout(g, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        boot.is_alive()
    }

    /// The hold is `store`: a read of the store would wait.
    #[must_use]
    pub fn store_held(&self) -> bool {
        *lock(&self.hold) == Some(Hold::Store)
    }

    /// Waits while the hold is `store` (a read of the store by a request
    /// waits for it as the async mutex makes it: server.rs:326, 347, 441);
    /// false when the boot ended first.
    pub fn wait_store_free(&self, boot: &Boot) -> bool {
        let mut g = lock(&self.hold);
        while *g == Some(Hold::Store) {
            if !boot.is_alive() {
                return false;
            }
            g = self
                .hold_cv
                .wait_timeout(g, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        boot.is_alive()
    }

    /// Waits `ms`, or until `DELETE /faults` or the boot ends.
    /// Waits `ms`, or until a release after `since` (the count
    /// [`Sim::take_fault_at`] read), or until the node goes down.
    pub fn wait_released(&self, boot: &Boot, ms: u64, since: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut g = lock(&self.released);
        while *g == since && boot.is_alive() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            g = self
                .release_cv
                .wait_timeout(g, left.min(Duration::from_millis(50)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Clears every fault and releases every delay taken before.
    pub fn clear_faults(&self) {
        let mut faults = lock(&self.faults);
        faults.clear();
        *lock(&self.released) += 1;
        drop(faults);
        self.release_cv.notify_all();
    }

    /// Resets the node: every connection ends now, the API stays down for
    /// `reboot_ms`, a hold ends, and the next boot starts from the flash.
    /// `cause` is what the next boot is told. Returns false when a reset is
    /// already under way.
    pub fn reboot(self: &Arc<Self>, cause: Cause) -> bool {
        if self.rebooting.swap(true, Ordering::SeqCst) {
            return false;
        }
        let old = self.current();
        old.alive.store(false, Ordering::SeqCst);
        for (_, s) in lock(&old.conns).drain() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        self.set_hold(None);
        self.release_cv.notify_all();
        let sim = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(sim.reboot_ms));
            let next = boot(&sim, cause);
            *lock(&sim.boot) = next;
            sim.rebooting.store(false, Ordering::SeqCst);
        });
        true
    }
}

/// A boot (node.rs:260-442): the settings and the program from flash, a
/// record that does not say stopped written so first, the list, the
/// compile, the step machine, then the steps boot still has to write
/// down, for up to 3 s, before the network; then the scan loop.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn boot(sim: &Arc<Sim>, cause: Cause) -> Arc<Boot> {
    let mut flash = lock(&sim.flash);
    let settings = flash.settings.clone();
    let found = flash.reread().clone();
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let map_ok = !matches!(iomap::stored_map(&saved_map, false), StoredMap::Unusable(_));
    let early = runstate::before_compile(&found, cause, map_ok);
    if early.write {
        match flash.write_flag(true) {
            Ok(()) => eprintln!("program: written down as stopped before it is loaded"),
            Err(e) => eprintln!("program: could not write it down as stopped ({e})"),
        }
    }
    let found = flash.reread().clone();
    drop(flash);
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let mut map_error = None;
    let map = match iomap::stored_map(&saved_map, false) {
        StoredMap::Factory => IoMap::factory(FACTORY_HOST, "rio"),
        StoredMap::Runs(m) => m,
        StoredMap::Unusable(why) => {
            eprintln!("io map: the saved list cannot run here ({why}); no devices, and nothing starts");
            map_error = Some(why);
            IoMap {
                devices: Vec::new(),
                points: Vec::new(),
                shares: Vec::new(),
                text: saved_map.clone(),
            }
        }
    };
    let mut program: Option<(String, String, Program)> = None;
    let mut uncompiled = false;
    match found.stored().filter(|s| !s.source.trim().is_empty()) {
        Some(stored) if map_error.is_none() => match compile(&stored.source, SIZES) {
            Ok(p) => program = Some((stored.name.clone(), stored.source.clone(), p)),
            Err(diags) => {
                uncompiled = true;
                eprintln!("program: the stored program no longer compiles:");
                for d in &diags {
                    eprintln!("  {}: {}", d.pos, d.msg);
                }
            }
        },
        Some(_) | None => {}
    }
    let steps = Sequence::boot(
        &found,
        runstate::Boot {
            loads: program.is_some(),
            map_ok: map_error.is_none(),
            cause,
            was_running: early.was_running,
        },
    );
    let plans: Vec<Plan> = (0..map.devices.len()).map(|k| map.plan(k)).collect();
    let devices = map
        .devices
        .iter()
        .map(|d| DeviceLive {
            name: d.id.clone(),
            address: format!(
                "{}.{}.{}.{}:{}",
                d.host[0], d.host[1], d.host[2], d.host[3], d.port
            ),
            ..DeviceLive::default()
        })
        .collect();
    let mut live = Live {
        devices,
        io_map: map.text.clone(),
        shares: map.shares.clone(),
        out: Outputs::new(map.shares.clone()),
        zeros: Zeros::new(&kinds(&plans)),
        map_error,
        steps: Some(steps),
        ..Live::default()
    };
    if let Some((name, source, p)) = &program {
        live.module.name.clone_from(name);
        live.module.source.clone_from(source);
        live.module.state = Some(State::Stopped);
        live.module.signals = signals_of(p, &map, &[0; IO_BYTES], &[0; IO_BYTES], &[]);
    }
    let number = sim.boots.fetch_add(1, Ordering::SeqCst) + 1;
    let boot = Arc::new(Boot {
        started: Instant::now(),
        alive: AtomicBool::new(true),
        live: Mutex::new(live),
        exec: Mutex::new(()),
        map,
        plans,
        settings,
        conns: Mutex::new(HashMap::new()),
        advance_ms: AtomicU64::new(0),
        waiting: Mutex::new(None),
        number,
    });
    links(sim, &boot);
    let mut runner = Runner::new(Arc::clone(sim), Arc::clone(&boot), saved_map);
    boot.with(|live| live.boot_uncompiled = uncompiled);
    if let Some((_, _, p)) = program {
        runner.load(p);
    }
    // node.rs:433-442: what boot still has to write down, before the
    // network (the API is not up until this returns).
    let boot_steps = Instant::now();
    while boot_steps.elapsed() < Duration::from_secs(3) && boot.is_alive() {
        if runner.drive() {
            continue;
        }
        if !runner.is_waiting() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (s, b) = (Arc::clone(sim), Arc::clone(&boot));
    std::thread::spawn(move || scan_loop(&s, &b, runner));
    boot
}

/// How each device takes its outputs (io.rs:192-204, copied).
fn kinds(plans: &[Plan]) -> Vec<Kind> {
    plans
        .iter()
        .map(|p| match p {
            Plan::Modbus(m) if m.writes.is_empty() => Kind::NoOutputs,
            Plan::Modbus(_) => Kind::Answers,
            Plan::Enip(e) if e.link.o_to_t_len == 0 => Kind::NoOutputs,
            Plan::Enip(_) => Kind::Silent,
        })
        .collect()
}

/// The link tasks (io.rs), as the test tool's answers: an up device's
/// round goes, so its link is up and zeroed outputs it owes reach it (a
/// Modbus write answered, an EtherNet/IP packet sent); a down one's link
/// is down with its error; a held one says nothing new and takes nothing.
/// A Modbus device the map names no point of has nothing to say about its
/// link (io.rs:243-247). Runs every scan tick and once at boot.
pub fn links(sim: &Sim, boot: &Boot) {
    let answers: Vec<Answer> = boot.map.devices.iter().map(|d| sim.answer(&d.id)).collect();
    boot.with(|live| {
        for (k, answer) in answers.into_iter().enumerate() {
            let silent = matches!(
                boot.plans.get(k),
                Some(Plan::Modbus(p)) if p.reads.is_empty() && p.writes.is_empty()
            );
            if silent {
                continue;
            }
            let Some(d) = live.devices.get_mut(k) else {
                continue;
            };
            match answer {
                Answer::Down(e) => {
                    d.up = Some(false);
                    d.error = Some(e.unwrap_or_else(|| DEFAULT_DOWN.to_string()));
                    live.zeros.link(k, false);
                }
                Answer::Up => {
                    d.up = Some(true);
                    d.error = None;
                    live.zeros.link(k, true);
                    if live.zeros.due(k) {
                        let g = live.zeros.generation();
                        live.zeros.went(k, g);
                    }
                }
                Answer::Hold => {}
            }
        }
    });
}

/// The box API view of the state right now (state.rs:258-354). No heap
/// figures (an ESP heap has no meaning here) and no firmware half (a
/// board with one app slot answers 404).
#[must_use]
pub fn view(boot: &Boot) -> api::NodeView {
    let now = Instant::now();
    let since_boot = |t: Instant| ms(t.saturating_duration_since(boot.started));
    boot.with(|live| {
        let module = live.module.state.as_ref().map(|state| api::ModuleView {
            name: live.module.name.clone(),
            scan_ms: 10.0,
            state: state.clone(),
            scans: live.module.scans,
            overruns: live.module.late,
            last_overrun_ms_ago: live
                .module
                .last_overrun
                .map(|t| ms(now.saturating_duration_since(t))),
            timing: match (live.module.exec.spread(), live.module.lateness.spread()) {
                (Some(exec), Some(late)) => Some(Timing {
                    window: live.module.exec.len() as u64,
                    exec,
                    late,
                }),
                _ => None,
            },
            source: live.module.source.clone(),
        });
        let devices = live
            .devices
            .iter()
            .map(|d| api::DeviceView {
                name: d.name.clone(),
                state: match d.up {
                    None => "unknown",
                    Some(true) => "up",
                    Some(false) => "down",
                },
                error: d.error.clone(),
                address: Some(d.address.clone()),
            })
            .collect();
        let share_list = live
            .shares
            .iter()
            .enumerate()
            .map(|(k, s)| api::ShareView {
                name: s.name.clone(),
                ty: s.ty.word(),
                address: s.token(),
                writable: live.out.bank.writable >> k & 1 == 1,
                bound: live.out.bank.bound >> k & 1 == 1,
                value: ioplan::value_slot(&live.out.bank.image, s.fmt, s.at),
            })
            .collect();
        api::NodeView {
            module,
            signals: live.module.signals.clone(),
            devices,
            seq: live.seq,
            at_ms: live.at.map_or(0, since_boot),
            uptime_ms: since_boot(now),
            clock_offset_ms: live.clock_offset_ms,
            heap_used: 0,
            heap_peak: 0,
            heap_size: HEAP_SIZE,
            heap_external: None,
            mac: MAC,
            ip: live.ip,
            link_up: live.link_up,
            version: helmsman_nodecore::VERSION,
            board: BOARD,
            io_map: live.io_map.clone(),
            shares: share_list,
            one_block: false,
            check: Some(live.check.clone()),
            firmware: None,
            keeps_stop: KEEPS_STOP,
            stopped: live.steps.as_ref().and_then(Sequence::stopped),
            map_error: live.map_error.clone(),
        }
    })
}

/// The scan loop (node.rs:592-751): the link tasks' turn, the steps the
/// requests need, then the scan while the step machine says the program
/// runs, paced by `pace::next`. The bench and the report line are left
/// out; the report's link and address are kept.
#[allow(clippy::too_many_lines)]
fn scan_loop(sim: &Sim, boot: &Boot, mut runner: Runner) {
    let map = &boot.map;
    let shares: &[Share] = &map.shares;
    let mut image = Image::new(SIZES);
    let start = Instant::now();
    let us = |t: Instant| u64::try_from(t.saturating_duration_since(start).as_micros()).unwrap_or(u64::MAX);
    let period_us = u64::try_from(SCAN.as_micros()).unwrap_or(10_000);
    let mut due_us = period_us;
    let mut last_report = start;
    let mut scan_count: u64 = 0;
    loop {
        let due = start + Duration::from_micros(due_us);
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        if !boot.is_alive() {
            return;
        }
        let t0 = Instant::now();
        let late_us = u32::try_from(t0.saturating_duration_since(due).as_micros()).unwrap_or(u32::MAX);
        let was_late = t0 > due + SCAN;

        links(sim, boot);
        for _ in 0..8 {
            if !runner.drive() {
                break;
            }
        }
        if !boot.is_alive() {
            return;
        }

        let scans = boot.with(|live| live.steps.as_ref().is_some_and(Sequence::scans));
        let Runner {
            program,
            binds,
            share_binds,
            ..
        } = &mut runner;
        if let Some(p) = program.as_mut().filter(|_| scans) {
            let (inputs, bank_in, scan) = boot.with(|live| {
                let scan = live.out.begin(&mut image.q, &mut image.m);
                (live.inputs, live.out.bank.image, scan)
            });
            image.i[..IO_BYTES].copy_from_slice(&inputs);
            let now = start.elapsed();
            bind::apply_inputs(binds, p, map, &inputs);
            bind::apply_share_inputs(share_binds, p, shares, &bank_in);
            let result = p.scan_at(&mut image, now);
            let mut bank_out = [0u8; iomap::SHARE_BYTES];
            if result.is_ok() {
                bind::apply_outputs(binds, p, map, &mut image.q[..IO_BYTES]);
                bind::apply_share_outputs(share_binds, p, shares, &mut bank_out);
            }
            let exec_us = u32::try_from(t0.elapsed().as_micros()).unwrap_or(u32::MAX);
            scan_count += 1;
            let outputs: [u8; IO_BYTES] = image.q[..IO_BYTES].try_into().unwrap_or([0; IO_BYTES]);
            let refresh = scan_count.is_multiple_of(10);
            let signals = refresh.then(|| {
                let links = boot.with(|live| link_states(live));
                signals_of(p, map, &inputs, &outputs, &links)
            });
            let faulted = result.as_ref().err().map(|f| format!("{f}"));
            let next = pace::next(period_us, due_us, us(Instant::now()));
            let node_ms = boot.node_ms();
            boot.with(|live| {
                live.module.scans += 1;
                live.module.exec.push(exec_us);
                live.module.lateness.push(late_us);
                if was_late {
                    live.module.late += 1;
                    live.module.last_overrun = Some(t0);
                }
                if t0.elapsed() > SCAN || next.missed > 0 {
                    live.module.over += 1;
                }
                if let Some(text) = &faulted {
                    live.module.state = Some(State::Faulted(text.clone()));
                    live.out.zero();
                    live.zeros.begin(node_ms);
                    if let Some(s) = live.steps.as_mut() {
                        s.fault();
                    }
                } else {
                    live.out.publish(scan, &outputs, |bank| {
                        bind::publish_share_outputs(share_binds, shares, &bank_out, bank);
                    });
                }
                if let Some(s) = signals {
                    live.module.signals = s;
                    live.seq += 1;
                    live.at = Some(t0);
                }
            });
            if let Some(text) = faulted {
                eprintln!("fault: {text}");
            }
            due_us = next.at_us;
        } else {
            if scan_count.is_multiple_of(10) {
                boot.with(|live| {
                    live.seq += 1;
                    live.at = Some(t0);
                });
            }
            scan_count += 1;
            due_us = pace::next(period_us, due_us, us(Instant::now())).at_us;
        }
        if ms(last_report.elapsed()) >= sim.report_ms {
            last_report = Instant::now();
            // node.rs:712-720: the link and the address as the stack has
            // them. The stand-in has the settings' static address, and no
            // DHCP lease to report.
            let ip = match boot.settings.net {
                Net::Static { ip, .. } => Some(ip),
                Net::Dhcp => None,
            };
            boot.with(|live| {
                live.link_up = true;
                live.ip = ip;
            });
        }
    }
}

/// The comms check, as the node's check task runs it (check.rs),
/// asking the test tool's answers where the firmware dials a device. A
/// device outside the node's subnet is failed first with the firmware's
/// reason, whatever its answer.
pub fn run_check(sim: &Arc<Sim>, boot: &Arc<Boot>) {
    let text = boot.with(|live| live.check.text.clone());
    if let Ok(map) = iomap::parse(&text) {
        for (k, device) in map.devices.iter().enumerate() {
            // The check is a task on the P4's one executor (node.rs:526-529):
            // it waits its turn there, so a `step` hold stalls it too.
            boot.turn();
            let verdict = if let Some(why) = off_subnet(&boot.settings.net, device.host) {
                Verdict::Failed(why)
            } else {
                loop {
                    if !boot.is_alive() {
                        return;
                    }
                    match sim.answer(&device.id) {
                        Answer::Up => break Verdict::Answered { ms: 1 },
                        Answer::Down(e) => {
                            break Verdict::Failed(e.unwrap_or_else(|| DEFAULT_DOWN.to_string()));
                        }
                        Answer::Hold => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            };
            if !boot.is_alive() {
                return;
            }
            boot.with(|live| live.check.set(k, verdict));
        }
    }
    boot.turn();
    let now = boot.uptime_ms();
    boot.with(|live| live.check.finish(now));
}
