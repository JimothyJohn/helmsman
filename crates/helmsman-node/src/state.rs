//! What the scan loop, the I/O task and the HTTP server share: the live
//! image, the module's counters, the device link's state, and the step
//! machine requests are taken by and the scan loop carries out. One
//! blocking mutex (critical section); every
//! holder copies out and releases, nothing awaits while holding it.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::Instant;
use helmsman_iec::Program;
use helmsman_nodecore::api::{self, SignalValue, SignalView, Spread, State, Timing};
use helmsman_nodecore::outputs::Outputs;
use helmsman_nodecore::sequence::{Sequence, Ticket};
use helmsman_nodecore::settings::Settings;
use helmsman_nodecore::zeros::Zeros;

/// Bytes of the image the I/O task moves each way (the E1213: DI bits in
/// byte 0 of the inputs, DO bits in byte 0 of the outputs).
pub const IO_BYTES: usize = 4;
/// A Stop on this board is written down before its reply, survives any
/// restart, and no boot starts the program.
pub const KEEPS_STOP: bool = true;
/// Scans the timing numbers cover.
pub const WINDOW: usize = 128;

/// A ring of the newest scans' times, µs.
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

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.n == 0
    }
}

/// The one module.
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

/// The device link.
#[derive(Default)]
pub struct DeviceLive {
    pub name: String,
    pub address: String,
    /// `None` before the first attempt.
    pub up: Option<bool>,
    pub error: Option<String>,
    pub reconnects: u32,
}

/// What a request taken by the [`Sequence`] carries, kept by its ticket
/// until the step that needs it. The sequence runs one at a time.
#[derive(Clone)]
pub enum Job {
    /// A program on the list the node has.
    Deploy { name: String, source: String },
    /// A program and a new list, written in one frame.
    DeployMap {
        name: String,
        source: String,
        map: String,
    },
    /// A new list.
    Map(String),
    /// New settings.
    Settings(Settings),
}

pub struct Live {
    pub inputs: [u8; IO_BYTES],
    /// What the link sends (this board has no shares).
    pub out: Outputs<IO_BYTES>,
    pub module: ModuleLive,
    pub device: DeviceLive,
    /// The I/O map text the node runs (card node-io-map): what
    /// `/api/io_map` and the settings page show.
    pub io_map: String,
    /// Publication count and time, bumped by the scan loop when the
    /// signals were refreshed.
    pub seq: u64,
    pub at: Option<Instant>,
    /// The order requests are carried out in; set at boot.
    pub steps: Option<Sequence>,
    /// What each taken request carries.
    pub jobs: Vec<(Ticket, Job)>,
    /// The program a Stop stopped, named when it was taken.
    pub stop_names: Vec<(Ticket, Option<String>)>,
    /// A deploy's checker lines, for its reply.
    pub refused: Vec<(Ticket, Vec<String>)>,
    /// A write failed in this boot and left flash holding a record other
    /// than the one before it, and flash does not hold the loaded program
    /// on the list it runs on: a list save would pair a list with a
    /// program nobody ran with it, so it is refused until the restart.
    pub diverged: bool,
    /// The last list save was refused by that guard after it stopped the
    /// program (its reply says so).
    pub list_refused: bool,
    /// The zeros' way to the block.
    pub zeros: Zeros,
    /// The reply of the request being saved went out.
    pub flushed: bool,
    /// Why the stored list cannot run here.
    pub map_error: Option<String>,
    pub link_up: bool,
    pub ip: Option<[u8; 4]>,
    /// Wall clock minus uptime in ms, set by `PUT /api/time`; RAM only.
    pub clock_offset_ms: Option<u64>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            inputs: [0; IO_BYTES],
            out: Outputs::new(Vec::new()),
            module: ModuleLive::default(),
            device: DeviceLive::default(),
            io_map: String::new(),
            seq: 0,
            at: None,
            steps: None,
            jobs: Vec::new(),
            stop_names: Vec::new(),
            refused: Vec::new(),
            diverged: false,
            list_refused: false,
            zeros: Zeros::new(&[]),
            flushed: false,
            map_error: None,
            link_up: false,
            ip: None,
            clock_offset_ms: None,
        }
    }
}

pub type Shared = Mutex<CriticalSectionRawMutex, RefCell<Live>>;

/// Runs `f` with the state.
pub fn with<R>(shared: &Shared, f: impl FnOnce(&mut Live) -> R) -> R {
    shared.lock(|cell| f(&mut cell.borrow_mut()))
}

/// The box API view of the state right now, for the router and the stream.
#[must_use]
pub fn view(
    shared: &Shared,
    mac: [u8; 6],
    board: &'static str,
    heap_size: usize,
    scan_ms: f64,
) -> api::NodeView {
    let now = Instant::now();
    with(shared, |live| {
        let module = live.module.state.as_ref().map(|state| api::ModuleView {
            name: live.module.name.clone(),
            scan_ms,
            state: state.clone(),
            scans: live.module.scans,
            overruns: live.module.late,
            last_overrun_ms_ago: live
                .module
                .last_overrun
                .map(|t| now.saturating_duration_since(t).as_millis()),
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
        let devices = if live.device.name.is_empty() {
            Vec::new()
        } else {
            alloc::vec![api::DeviceView {
                name: live.device.name.clone(),
                state: match live.device.up {
                    None => "unknown",
                    Some(true) => "up",
                    Some(false) => "down",
                },
                error: live.device.error.clone(),
                address: Some(live.device.address.clone()),
            }]
        };
        let io_map = if !live.io_map.is_empty() {
            live.io_map.clone()
        } else if live.device.name.is_empty() {
            String::new()
        } else {
            alloc::format!("device {} modbus-tcp {}\n", live.device.name, live.device.address)
        };
        api::NodeView {
            module,
            signals: live.module.signals.clone(),
            devices,
            seq: live.seq,
            at_ms: live.at.map_or(0, |t| t.as_millis()),
            uptime_ms: now.as_millis(),
            clock_offset_ms: live.clock_offset_ms,
            heap_used: esp_alloc::HEAP.used(),
            heap_peak: esp_alloc::HEAP.stats().max_usage,
            heap_size,
            heap_external: None,
            mac,
            ip: live.ip,
            link_up: live.link_up,
            version: helmsman_nodecore::VERSION,
            board,
            io_map,
            shares: Vec::new(),
            one_block: true,
            check: None,
            firmware: None,
            keeps_stop: KEEPS_STOP,
            stopped: live.steps.as_ref().and_then(Sequence::stopped),
            map_error: live.map_error.clone(),
        }
    })
}

/// The block's point names in image order, from the I/O map
/// (`helmsman_nodecore::iomap`): index `k` is bit `k % 8` of byte `k / 8`;
/// `None` where the map names no point.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PointNames {
    pub inputs: Vec<Option<String>>,
    pub outputs: Vec<Option<String>>,
}

impl PointNames {
    /// The names a map gives its points.
    #[must_use]
    pub fn of(block: &helmsman_nodecore::iomap::OneBlock) -> Self {
        Self {
            inputs: block.inputs.clone(),
            outputs: block.outputs.clone(),
        }
    }
}

/// The node's signals: the block's points as the I/O task moves them,
/// named by the map (`names`), then the program's ports with their
/// values. The runtime does not list located variables (`AT %IX0.0`), so
/// the points are read here from the image.
#[must_use]
pub fn signals_of(
    program: &Program,
    inputs: &[u8; IO_BYTES],
    outputs: &[u8; IO_BYTES],
    names: &PointNames,
) -> Vec<SignalView> {
    let bit = |image: &[u8; IO_BYTES], k: usize| image.get(k / 8).is_some_and(|b| b & (1 << (k % 8)) != 0);
    let point = |dir: &'static str, image: &[u8; IO_BYTES], k: usize, name: &Option<String>| {
        name.as_ref().map(|n| SignalView {
            name: n.clone(),
            dir,
            value: Some(SignalValue::Bool(bit(image, k))),
            quality: "good",
            point_error: None,
            sim: false,
        })
    };
    let mut out: Vec<SignalView> = names
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(k, n)| point("in", inputs, k, n))
        .chain(
            names
                .outputs
                .iter()
                .enumerate()
                .filter_map(|(k, n)| point("out", outputs, k, n)),
        )
        .collect();
    out.extend(program.ports().iter().map(|p| {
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
