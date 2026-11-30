//! The node itself: what one boot of the firmware holds (the live state the
//! scan loop, the I/O tasks and the HTTP server share), the scan loop, the
//! flash it boots from, and the reboot.
//!
//! Each part says which firmware code it follows. The boot is
//! `crates/helmsman-node-p4/src/bin/node.rs` (`main`), the shared state is
//! `state.rs`, the flash is `flash.rs` with `helmsman-nodecore`'s record
//! layout (`program.rs`) deciding what fits. A reboot is a fresh [`Boot`]: the
//! live state starts over from what is "on flash" (the [`Store`]), which is
//! also how the firmware's `software_reset` behaves.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use helmsman_iec::{Image, ImageSizes, Program, compile};
use helmsman_nodecore::api::{self, SignalValue, SignalView, Spread, State, Timing};
use helmsman_nodecore::check::{Check, Verdict, off_subnet};
use helmsman_nodecore::iomap::{self, Dir, IoMap, Share};
use helmsman_nodecore::ioplan::{self, Plan};
use helmsman_nodecore::modbus_server::ShareBank;
use helmsman_nodecore::program::{self, Stored};
use helmsman_nodecore::router::Control;
use helmsman_nodecore::settings::Settings;

use crate::bind;

/// Bytes of the process image the I/O tasks move each way
/// (state.rs:23).
pub const IO_BYTES: usize = iomap::IMAGE_BYTES;
/// The image a program is compiled against (node.rs:77-81).
pub const SIZES: ImageSizes = ImageSizes {
    i: IO_BYTES,
    q: IO_BYTES,
    m: 64,
};
/// The scan period (node.rs:65).
pub const SCAN: Duration = Duration::from_millis(10);
/// How long the scan loop has to take a deploy or a control (server.rs:35).
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(2);
/// The factory network address and prefix, no gateway (settings.rs:46-49).
/// What the node reports as its own; nothing is bound to it.
pub const MAC: [u8; 6] = [0x02, 0x48, 0x4d, 0x4e, 0x53, 0x01];
/// The board the stand-in reports. The firmware's is "Waveshare ESP32-P4-ETH"
/// (board.rs:21); nothing in the canvas keys on it.
pub const BOARD: &str = "Skipper stand-in (helmsman-nodesim)";
/// The heap the firmware has (node.rs:55), for the node's report.
pub const HEAP_SIZE: usize = 288 * 1024;
/// The factory block's address (node.rs:58-61), for a node with no map.
const FACTORY_HOST: [u8; 4] = [192, 168, 3, 60];

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------
// Shared state (state.rs).

/// Scans the timing numbers cover (state.rs:25).
const WINDOW: usize = 128;

/// A ring of the newest scans' times, µs (state.rs:28-79, copied).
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

/// The one module (state.rs:83-94).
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

/// One device's link (state.rs:98-105).
#[derive(Default)]
pub struct DeviceLive {
    pub name: String,
    pub address: String,
    /// `None` before the first attempt.
    pub up: Option<bool>,
    pub error: Option<String>,
}

/// What a request asked the scan loop to do (state.rs:128-139).
pub enum Pending {
    Deploy { name: String, source: String },
    Control(Control),
}

/// What became of a deploy (state.rs:143).
pub type DeployResult = Result<(), Vec<String>>;

pub struct Live {
    pub inputs: [u8; IO_BYTES],
    pub outputs: [u8; IO_BYTES],
    pub module: ModuleLive,
    pub devices: Vec<DeviceLive>,
    pub io_map: String,
    pub shares: Vec<Share>,
    pub bank: ShareBank,
    pub seq: u64,
    pub at: Option<Instant>,
    pub pending: Option<Pending>,
    pub controlled: Option<&'static str>,
    pub deployed: Option<DeployResult>,
    pub check: Check,
    pub clock_offset_ms: Option<u64>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            inputs: [0; IO_BYTES],
            outputs: [0; IO_BYTES],
            module: ModuleLive::default(),
            devices: Vec::new(),
            io_map: String::new(),
            shares: Vec::new(),
            bank: ShareBank::default(),
            seq: 0,
            at: None,
            pending: None,
            controlled: None,
            deployed: None,
            check: Check::default(),
            clock_offset_ms: None,
        }
    }
}

/// How a device's link stands, for the points on it (state.rs:325-330).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkState {
    pub down: bool,
    pub error: Option<String>,
}

/// The node's signals (state.rs:358-401, copied).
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
// The flash (flash.rs). Only the program slots and what fits them: the
// settings record is fixed (see `Sim::settings`).

/// Why a write to flash failed (flash.rs:22-42; the texts are the
/// firmware's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    TooBig,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooBig => write!(f, "the program does not fit its flash slot"),
        }
    }
}

/// The program slots in the `nvs` partition, as last written. A slot is
/// valid when [`program::encode`] can frame it, which is the firmware's own
/// limit (flash.rs:238-241); there is no flash to wear or fail.
#[derive(Default)]
pub struct Store {
    program: Option<Stored>,
}

impl Store {
    /// A store holding `name`, `source` and `map` as a first write (what a
    /// flag of the command line stands for: a node that was set up before).
    pub fn seeded(name: &str, source: &str, map: &str) -> Result<Self, StoreError> {
        let mut s = Self::default();
        s.write_slot(name, source, map)?;
        Ok(s)
    }

    #[must_use]
    pub const fn program(&self) -> Option<&Stored> {
        self.program.as_ref()
    }

    /// flash.rs:217-221.
    pub fn write_program(&mut self, name: &str, source: &str) -> Result<(), StoreError> {
        let map = self.program.as_ref().map(|p| p.map.clone()).unwrap_or_default();
        self.write_slot(name, source, &map)
    }

    /// flash.rs:229-236.
    pub fn write_map(&mut self, map: &str) -> Result<(), StoreError> {
        let (name, source) = self
            .program
            .as_ref()
            .map(|p| (p.name.clone(), p.source.clone()))
            .unwrap_or_default();
        self.write_slot(&name, &source, map)
    }

    /// flash.rs:238-263 without the flash driver.
    fn write_slot(&mut self, name: &str, source: &str, map: &str) -> Result<(), StoreError> {
        let (slot, seq) = program::next(self.program.as_ref());
        let mut frame = vec![0xFFu8; program::SLOT_LEN];
        program::encode(name, source, map, seq, &mut frame).map_err(|_| StoreError::TooBig)?;
        self.program = Some(Stored {
            slot,
            seq,
            name: name.to_string(),
            source: source.to_string(),
            map: map.to_string(),
        });
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The test tool's own state: faults, device answers, the log. All of it
// survives a reboot.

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
    Delay(u64),
    Drop,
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
    /// Held by the scan loop from taking a request to publishing its
    /// result. The firmware's single executor cannot run a request's task
    /// between those two points; threads can, so the request waits here.
    pub applying: Mutex<()>,
    pub map: IoMap,
    pub settings: Settings,
    pub conns: Mutex<HashMap<u64, std::net::TcpStream>>,
}

impl Boot {
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Live) -> R) -> R {
        f(&mut lock(&self.live))
    }

    pub fn uptime_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// The whole stand-in: what outlives a boot.
pub struct Sim {
    pub settings: Settings,
    pub reboot_ms: u64,
    pub store: Mutex<Store>,
    pub faults: Mutex<HashMap<Step, Fault>>,
    pub answers: Mutex<HashMap<String, Answer>>,
    pub log: Mutex<Vec<LogEntry>>,
    pub boots: AtomicU64,
    pub boot: Mutex<Arc<Boot>>,
    pub rebooting: AtomicBool,
    /// Bumped by `DELETE /faults`: a delayed reply that sees it change
    /// answers at once.
    pub released: Mutex<u64>,
    pub release_cv: Condvar,
    pub conn_ids: AtomicU64,
}

impl Sim {
    #[must_use]
    pub fn current(&self) -> Arc<Boot> {
        lock(&self.boot).clone()
    }

    /// Takes the armed fault of `step` for one request, if there is one.
    pub fn take_fault(&self, step: Step) -> Option<Mode> {
        let mut faults = lock(&self.faults);
        let f = faults.get_mut(&step)?;
        let mode = f.mode;
        f.times -= 1;
        if f.times == 0 {
            faults.remove(&step);
        }
        Some(mode)
    }

    /// The answer a device of this name is set to (the test tool's, not the
    /// firmware's).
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

    /// Waits `ms`, or until `DELETE /faults` or the boot ends.
    pub fn wait_released(&self, boot: &Boot, ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut g = lock(&self.released);
        let epoch = *g;
        while *g == epoch && boot.is_alive() {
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

    pub fn release_delayed(&self) {
        *lock(&self.released) += 1;
        self.release_cv.notify_all();
    }

    /// Resets the node: every connection ends now, the API stays down for
    /// `reboot_ms`, and the next boot starts from what is on flash. Returns
    /// false when a reset is already under way.
    pub fn reboot(self: &Arc<Self>) -> bool {
        if self.rebooting.swap(true, Ordering::SeqCst) {
            return false;
        }
        let old = self.current();
        old.alive.store(false, Ordering::SeqCst);
        for (_, s) in lock(&old.conns).drain() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        self.release_cv.notify_all();
        let sim = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(sim.reboot_ms));
            let next = boot(&sim);
            *lock(&sim.boot) = next;
            sim.rebooting.store(false, Ordering::SeqCst);
        });
        true
    }
}

/// What a boot does with the flash (node.rs:243-355, 505-520) and the
/// tasks it starts. The link tasks are the test tool's answers: every
/// device is up unless told otherwise, and a Modbus device the map names no
/// point of has nothing to say about its link (io.rs:236-241).
#[must_use]
pub fn boot(sim: &Arc<Sim>) -> Arc<Boot> {
    let settings = sim.settings.clone();
    let stored = lock(&sim.store).program().cloned();
    let mut program: Option<(String, String, Program)> = None;
    if let Some(stored) = &stored {
        match compile(&stored.source, SIZES) {
            Ok(p) => program = Some((stored.name.clone(), stored.source.clone(), p)),
            Err(diags) => {
                eprintln!("program: the stored program no longer compiles:");
                for d in &diags {
                    eprintln!("  {}: {}", d.pos, d.msg);
                }
            }
        }
    }
    let stored_map = stored.map(|p| p.map).unwrap_or_default();
    let map = if stored_map.trim().is_empty() {
        IoMap::factory(FACTORY_HOST, "rio")
    } else {
        match iomap::parse(&stored_map) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("io map: the stored map no longer parses ({e}); the factory map");
                IoMap::factory(FACTORY_HOST, "rio")
            }
        }
    };
    let devices = map
        .devices
        .iter()
        .enumerate()
        .map(|(k, d)| {
            let no_points =
                matches!(map.plan(k), Plan::Modbus(p) if p.reads.is_empty() && p.writes.is_empty());
            let answer = sim.answer(&d.id);
            let (up, error) = match answer {
                Answer::Down(e) => (Some(false), Some(e.unwrap_or_else(|| DEFAULT_DOWN.to_string()))),
                _ if no_points => (None, None),
                _ => (Some(true), None),
            };
            DeviceLive {
                name: d.id.clone(),
                address: format!(
                    "{}.{}.{}.{}:{}",
                    d.host[0], d.host[1], d.host[2], d.host[3], d.port
                ),
                up,
                error,
            }
        })
        .collect();
    let mut live = Live {
        devices,
        io_map: map.text.clone(),
        shares: map.shares.clone(),
        ..Live::default()
    };
    if let Some((name, source, p)) = &program {
        live.module.name.clone_from(name);
        live.module.source.clone_from(source);
        live.module.state = Some(State::Running);
        live.module.signals = signals_of(p, &map, &[0; IO_BYTES], &[0; IO_BYTES], &[]);
    }
    let boots = sim.boots.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = boots;
    let boot = Arc::new(Boot {
        started: Instant::now(),
        alive: AtomicBool::new(true),
        live: Mutex::new(live),
        applying: Mutex::new(()),
        map,
        settings,
        conns: Mutex::new(HashMap::new()),
    });
    let b = Arc::clone(&boot);
    std::thread::spawn(move || scan_loop(&b, program.map(|(_, _, p)| p)));
    boot
}

/// The box API view of the state right now (state.rs:231-322). No heap
/// figures of its own (an ESP heap has no meaning here), no firmware half
/// (a board with one app slot answers 404), and the link as up.
#[must_use]
pub fn view(boot: &Boot) -> api::NodeView {
    let now = Instant::now();
    let since_boot =
        |t: Instant| u64::try_from(t.saturating_duration_since(boot.started).as_millis()).unwrap_or(0);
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
                .map(|t| u64::try_from(now.saturating_duration_since(t).as_millis()).unwrap_or(u64::MAX)),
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
                writable: live.bank.writable >> k & 1 == 1,
                bound: live.bank.bound >> k & 1 == 1,
                value: ioplan::value_slot(&live.bank.image, s.fmt, s.at),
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
            ip: Some(helmsman_nodecore::settings::FACTORY_IP),
            link_up: true,
            version: helmsman_nodecore::VERSION,
            board: BOARD,
            io_map: live.io_map.clone(),
            shares: share_list,
            one_block: false,
            check: Some(live.check.clone()),
            firmware: None,
        }
    })
}

/// The links as the signals list needs them (state.rs:334-348).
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

/// Tells the Modbus server which shares a program's ports make writable
/// (node.rs:753-759); there is no server here, but the view shows them.
fn publish_share_masks(boot: &Boot, binds: &[bind::ShareBind], list: &[Share]) {
    let (writable, bound) = bind::share_masks(binds, list);
    boot.with(|live| {
        live.bank.writable = writable;
        live.bank.bound = bound;
    });
}

/// The scan loop (node.rs:505-709): the one thread that owns the program.
/// It takes a deploy or a control at the start of a scan, runs the program
/// unless stopped, and publishes the outputs and every tenth scan the
/// signals. The bench and report parts are left out.
#[allow(clippy::too_many_lines)]
fn scan_loop(boot: &Boot, first: Option<Program>) {
    let map = &boot.map;
    let shares: &[Share] = &map.shares;
    let mut image = Image::new(SIZES);
    let mut running = first;
    let mut binds = running
        .as_ref()
        .map(|p| bind::binds_of(p, map))
        .unwrap_or_default();
    let mut share_binds = running
        .as_ref()
        .map(|p| bind::share_binds_of(p, map))
        .unwrap_or_default();
    publish_share_masks(boot, &share_binds, shares);
    let mut stopped = false;
    let start = Instant::now();
    let mut tick = start + SCAN;
    let mut scan_count: u64 = 0;
    while boot.is_alive() {
        let wait = tick.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        if !boot.is_alive() {
            return;
        }
        let deadline = tick;
        tick += SCAN;
        let t0 = Instant::now();
        let late_us = u32::try_from(t0.saturating_duration_since(deadline).as_micros()).unwrap_or(u32::MAX);
        let was_late = t0 > deadline + SCAN;

        let applying = lock(&boot.applying);
        let pending = boot.with(|live| live.pending.take());
        match pending {
            Some(Pending::Deploy { name, source }) => {
                let old_source = boot.with(|live| live.module.source.clone());
                running = None;
                let result = match compile(&source, SIZES) {
                    Ok(p) => {
                        binds = bind::binds_of(&p, map);
                        share_binds = bind::share_binds_of(&p, map);
                        publish_share_masks(boot, &share_binds, shares);
                        running = Some(p);
                        stopped = false;
                        boot.with(|live| {
                            live.module.name.clone_from(&name);
                            live.module.source = source;
                            live.module.state = Some(State::Running);
                            live.module.scans = 0;
                            live.module.late = 0;
                            live.module.over = 0;
                            live.module.last_overrun = None;
                            live.module.exec = Ring::default();
                            live.module.lateness = Ring::default();
                        });
                        Ok(())
                    }
                    Err(diags) => {
                        let errors: Vec<String> =
                            diags.iter().map(|d| format!("{}: {}", d.pos, d.msg)).collect();
                        if !old_source.is_empty() {
                            match compile(&old_source, SIZES) {
                                Ok(p) => {
                                    binds = bind::binds_of(&p, map);
                                    share_binds = bind::share_binds_of(&p, map);
                                    publish_share_masks(boot, &share_binds, shares);
                                    running = Some(p);
                                }
                                Err(_) => boot.with(|live| {
                                    live.module.state = Some(State::Faulted(String::from(
                                        "deploy refused and the previous program could not be restored",
                                    )));
                                    live.outputs = [0; IO_BYTES];
                                    bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                                }),
                            }
                        }
                        Err(errors)
                    }
                };
                boot.with(|live| live.deployed = Some(result));
            }
            Some(Pending::Control(action)) => {
                let state = match (action, running.as_mut()) {
                    (Control::Stop, Some(_)) => {
                        stopped = true;
                        image.q.fill(0);
                        "stopped"
                    }
                    (Control::Run, Some(_)) => {
                        stopped = false;
                        "running"
                    }
                    (Control::Restart, Some(p)) => {
                        p.reset();
                        image.q.fill(0);
                        stopped = false;
                        "running"
                    }
                    (_, None) => "unknown",
                };
                boot.with(|live| {
                    live.controlled = Some(state);
                    live.module.state = match state {
                        "stopped" => Some(State::Stopped),
                        "running" => Some(State::Running),
                        _ => live.module.state.clone(),
                    };
                    if state == "stopped" {
                        live.outputs = [0; IO_BYTES];
                        bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                    }
                });
            }
            None => {}
        }
        drop(applying);

        if let Some(p) = running.as_mut().filter(|_| !stopped) {
            let (inputs, bank_in) = boot.with(|live| (live.inputs, live.bank.image));
            image.i[..IO_BYTES].copy_from_slice(&inputs);
            let now = start.elapsed();
            bind::apply_inputs(&binds, p, map, &inputs);
            bind::apply_share_inputs(&share_binds, p, shares, &bank_in);
            let result = p.scan_at(&mut image, now);
            let mut bank_out = [0u8; iomap::SHARE_BYTES];
            if result.is_ok() {
                bind::apply_outputs(&binds, p, map, &mut image.q[..IO_BYTES]);
                bind::apply_share_outputs(&share_binds, p, shares, &mut bank_out);
            }
            let share_ok = result.is_ok();
            let exec_us = u32::try_from(t0.elapsed().as_micros()).unwrap_or(u32::MAX);
            scan_count += 1;
            let outputs: [u8; IO_BYTES] = image.q[..IO_BYTES].try_into().unwrap_or([0; IO_BYTES]);
            let refresh = scan_count.is_multiple_of(10);
            let faulted = result.as_ref().err().map(|f| format!("{f}"));
            boot.with(|live| {
                let signals = refresh.then(|| signals_of(p, map, &inputs, &outputs, &link_states(live)));
                live.module.scans += 1;
                live.module.exec.push(exec_us);
                live.module.lateness.push(late_us);
                if was_late {
                    live.module.late += 1;
                    live.module.last_overrun = Some(t0);
                }
                if t0.elapsed() > SCAN {
                    live.module.over += 1;
                }
                match &faulted {
                    Some(text) => {
                        live.module.state = Some(State::Faulted(text.clone()));
                        live.outputs = [0; IO_BYTES];
                        bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                    }
                    None => live.outputs = outputs,
                }
                if share_ok {
                    bind::publish_share_outputs(&share_binds, shares, &bank_out, &mut live.bank.image);
                }
                if let Some(s) = signals {
                    live.module.signals = s;
                    live.seq += 1;
                    live.at = Some(t0);
                }
            });
            if faulted.is_some() {
                stopped = true;
            }
        } else if scan_count.is_multiple_of(10) {
            scan_count += 1;
            boot.with(|live| {
                live.seq += 1;
                live.at = Some(t0);
            });
        } else {
            scan_count += 1;
        }
    }
}

/// The comms check, as the node's check task runs it (check.rs:45-131),
/// asking the test tool's answers where the firmware dials a device. A
/// device outside the node's subnet is failed first with the firmware's
/// reason, whatever its answer (check.rs:84-86).
pub fn run_check(sim: &Arc<Sim>, boot: &Arc<Boot>) {
    let text = boot.with(|live| live.check.text.clone());
    if let Ok(map) = iomap::parse(&text) {
        for (k, device) in map.devices.iter().enumerate() {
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
    let now = boot.uptime_ms();
    boot.with(|live| live.check.finish(now));
}
