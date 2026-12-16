//! What the API knows that does not change while the box runs: each
//! signal's name, type, direction, unit, binding and writer; each module's
//! source, manifest, schedule, windows and trace tap; the device links.
//! Built once at startup, before the scheduler takes the runtime.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use helmsman_iec::{Port, PortDir};
use helmsman_io::text::Show;
use helmsman_io::{Binding, Dir, IoMap, Ty, Value};
use serde_json::{Value as Json, json};

use crate::manifest::Manifest;
use crate::signals::SignalTable;
use crate::{Runtime, TraceTap, Window};

/// One signal.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalInfo {
    pub name: String,
    pub ty: Ty,
    pub dir: Dir,
    pub unit: Option<String>,
    /// The display range, limits and decimals the map gives it.
    pub show: Option<Show>,
    /// Where it comes from or goes to, as JSON (`{"kind":"device",...}`).
    pub binding: Json,
    /// A placeholder no device backs (`sim` in the I/O map).
    pub sim: bool,
    /// Who drives it: a module, `calendar`, or nobody (`None`): an input
    /// read from a device, or an output no module drives (it stays safe).
    pub writer: Option<String>,
    /// Outputs: the value it goes to when its writer stops.
    pub safe: Option<Value>,
}

/// One module.
#[derive(Debug, Clone)]
pub struct ModuleInfo {
    pub name: String,
    /// Where it was loaded from (a file or a module directory).
    pub origin: String,
    pub period: Duration,
    pub i: Window,
    pub q: Window,
    pub source: String,
    /// Modules loaded from a directory have one.
    pub manifest: Option<Manifest>,
    /// The program's `VAR_INPUT`s and `VAR_OUTPUT`s.
    pub ports: Vec<Port>,
    pub tap: Option<TraceTap>,
}

/// Everything fixed at startup.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// In [`SignalTable`] order.
    pub signals: Vec<SignalInfo>,
    /// In scan order ([`Runtime::names`]).
    pub modules: Vec<ModuleInfo>,
}

impl Catalog {
    /// The signals of `table` described from `map` (the I/O map it was
    /// built from, if any) and the modules of `rt`. Signals past the
    /// map's are the box's own inputs (the calendar's).
    #[must_use]
    pub fn signals(table: &SignalTable, map: Option<&IoMap>, modules: &[ModuleInfo]) -> Vec<SignalInfo> {
        (0..table.len())
            .filter_map(|i| {
                let name = table.name(i)?.to_string();
                let (dir, ty) = table.signal(i)?;
                let mapped = map.and_then(|m| m.signals.get(i)).filter(|s| s.name == name);
                let binding = match mapped.map(|s| &s.binding) {
                    Some(Binding::Device { device, point }) => {
                        json!({ "kind": "device", "device": device, "point": point })
                    }
                    Some(Binding::Local { channel }) => json!({ "kind": "box", "channel": channel }),
                    Some(Binding::Module { module }) => json!({ "kind": "module", "module": module }),
                    Some(Binding::Screen { tile }) => json!({ "kind": "screen", "tile": tile }),
                    Some(Binding::Sim) => json!({ "kind": "sim" }),
                    None => json!({ "kind": "calendar" }),
                };
                let driver = || {
                    modules
                        .iter()
                        .find(|m| {
                            m.ports
                                .iter()
                                .any(|p| p.dir == PortDir::Output && p.name.eq_ignore_ascii_case(&name))
                        })
                        .map(|m| m.name.clone())
                };
                let writer = match dir {
                    Dir::Out => table.writer(i).map(str::to_string).or_else(driver),
                    Dir::In => table.source(i).map(str::to_string),
                };
                Some(SignalInfo {
                    unit: table.unit(i).map(str::to_string),
                    show: table.show(i),
                    safe: table.safe(i),
                    sim: table.is_sim(i),
                    name,
                    ty,
                    dir,
                    binding,
                    writer,
                })
            })
            .collect()
    }

    /// Index of a module by exact name.
    #[must_use]
    pub fn module(&self, name: &str) -> Option<usize> {
        self.modules.iter().position(|m| m.name == name)
    }

    /// Index of a signal by name in any ASCII case, as ST and the table
    /// match them.
    #[must_use]
    pub fn signal(&self, name: &str) -> Option<usize> {
        self.signals
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
    }
}

impl ModuleInfo {
    /// A module as the runtime holds it, with its source and manifest.
    #[must_use]
    pub fn of(
        rt: &Runtime,
        name: &str,
        origin: String,
        source: String,
        manifest: Option<Manifest>,
    ) -> Option<Self> {
        let (period, i, q) = rt.schedule(name)?;
        Some(Self {
            name: name.into(),
            origin,
            period,
            i,
            q,
            source,
            manifest,
            ports: rt.module(name)?.program.ports(),
            tap: rt.tap(name),
        })
    }
}

/// A link's last state: up (`Ok`), down with why, or `None` before it reports.
pub type LinkState = Option<Result<(), String>>;

/// One tag a controller's symbol table lists: name (`Program:P.T` for a
/// program tag), Logix type (`struct` for anything not atomic), dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowsedTag {
    pub name: String,
    pub ty: String,
    pub dims: Vec<u32>,
}

/// Reads an observed controller's symbol table, read-only (see
/// `helmsman_io::logix::LogixDriver::browse`).
pub type Browser = Arc<dyn Fn() -> Result<Vec<BrowsedTag>, String> + Send + Sync>;

/// Each device link's last state, set by the link threads, and how to
/// browse the observed controllers among them.
#[derive(Default)]
pub struct Devices {
    links: Mutex<Vec<(String, LinkState)>>,
    browsers: Mutex<BTreeMap<String, Browser>>,
    /// Where each link found its device, as the driver reported it last
    /// (`helmsman_io::Driver::address`): the resolved address of a
    /// `mac=`, `cip=` or `modbus=` endpoint, or the host's.
    /// With the device line ([`crate::link::line`]) the link was built for,
    /// when it said.
    addresses: Mutex<BTreeMap<String, (String, Option<String>)>>,
    /// By link name: the protocol a device by its profile is on now.
    transports: Mutex<BTreeMap<String, String>>,
    /// By link name: what it says of its device's timing.
    health: Mutex<BTreeMap<String, Timing>>,
    /// By link name: the reason the box itself has taken the device off
    /// the network (a restart for its configuration). Listed as the
    /// device's state whatever its link reports meanwhile.
    held: Mutex<BTreeMap<String, String>>,
}

/// What a link says of its device's timing (`helmsman_plc::link::Health`
/// and the numbers behind it, in ms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// `healthy`, `slow` or `lost`.
    pub health: String,
    /// The update period the link measures, once it has its samples.
    pub measured_ms: Option<u64>,
    /// The poll period the link runs at.
    pub poll_ms: u64,
}

impl std::fmt::Debug for Devices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Devices")
            .field("links", &self.list())
            .finish_non_exhaustive()
    }
}

impl Devices {
    /// Links called `names`, state unknown until they report.
    #[must_use]
    pub fn new(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            links: Mutex::new(names.into_iter().map(|n| (n, None)).collect()),
            browsers: Mutex::new(BTreeMap::new()),
            addresses: Mutex::new(BTreeMap::new()),
            transports: Mutex::new(BTreeMap::new()),
            health: Mutex::new(BTreeMap::new()),
            held: Mutex::new(BTreeMap::new()),
        }
    }

    /// The box takes device `name` off the network on purpose (a restart
    /// for its configuration, `api::devconf`): until [`Devices::release`]
    /// it is listed lost with `reason`, not as a fault.
    pub fn hold(&self, name: &str, reason: &str) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), reason.to_string());
    }

    /// Ends a [`Devices::hold`].
    pub fn release(&self, name: &str) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
    }

    /// Why the box holds device `name` off the network, if it does.
    #[must_use]
    pub fn held(&self, name: &str) -> Option<String> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// Lets the box API browse device `name`'s tags (a controller it only
    /// observes) with `browse`.
    pub fn set_browser(&self, name: &str, browse: Browser) {
        self.browsers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), browse);
    }

    /// How to browse device `name`, if it can be browsed.
    #[must_use]
    pub fn browser(&self, name: &str) -> Option<Browser> {
        self.browsers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// Records a link going up (`None`) or down with its error.
    pub fn set(&self, name: &str, err: Option<String>) {
        let mut links = self.links.lock().unwrap_or_else(PoisonError::into_inner);
        let state = Some(err.map_or(Ok(()), Err));
        match links.iter_mut().find(|(n, _)| n == name) {
            Some(l) => l.1 = state,
            None => links.push((name.into(), state)),
        }
    }

    /// [`Devices::set`], with where the device was found when the driver
    /// knows (kept until the next report that knows).
    pub fn set_with(&self, name: &str, err: Option<String>, address: Option<String>) {
        self.set_found(name, err, address, None);
    }

    /// [`Devices::set_with`], saying which device line the link was built
    /// for (`LinkReport::line`): the address counts only for that line
    /// ([`Devices::address_for`]).
    pub fn set_found(&self, name: &str, err: Option<String>, address: Option<String>, line: Option<String>) {
        self.set(name, err);
        if let Some(a) = address {
            self.addresses
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.to_string(), (a, line));
        }
    }

    /// The protocol link `name` reaches its device over, for a device by
    /// its profile: set while the link is up on one, cleared when it goes
    /// down (the next transport is not known until one works).
    pub fn set_transport(&self, name: &str, transport: Option<String>) {
        let mut t = self.transports.lock().unwrap_or_else(PoisonError::into_inner);
        match transport {
            Some(v) => t.insert(name.to_string(), v),
            None => t.remove(name),
        };
    }

    /// Records what link `name` says of its device's timing: the health
    /// word (`healthy`, `slow`, `lost`), the update period it measures
    /// and the poll it runs at, in ms.
    pub fn set_health(&self, name: &str, health: &str, measured_ms: Option<u64>, poll_ms: u64) {
        self.health.lock().unwrap_or_else(PoisonError::into_inner).insert(
            name.to_string(),
            Timing {
                health: health.to_string(),
                measured_ms,
                poll_ms,
            },
        );
    }

    /// What link `name` says of its device's timing, once it reported.
    #[must_use]
    pub fn health(&self, name: &str) -> Option<Timing> {
        self.health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// The protocol link `name` is on now, if its driver picks one.
    #[must_use]
    pub fn transport(&self, name: &str) -> Option<String> {
        self.transports
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// Where link `name` last found its device, if its driver said.
    #[must_use]
    pub fn address(&self, name: &str) -> Option<String> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .map(|(a, _)| a.clone())
    }

    /// Where link `name` found its device, if it found it for `line` (the
    /// device's driver and endpoint as the running map has them now).
    #[must_use]
    pub fn address_for(&self, name: &str, line: &str) -> Option<String> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .and_then(|(a, l)| (l.as_deref() == Some(line)).then(|| a.clone()))
    }

    /// A link that a reload started: state unknown until it reports. A
    /// name already listed is left as it is.
    pub fn add(&self, name: &str) {
        let mut links = self.links.lock().unwrap_or_else(PoisonError::into_inner);
        if !links.iter().any(|(n, _)| n == name) {
            links.push((name.into(), None));
        }
    }

    /// A link that a reload ended for good.
    pub fn remove(&self, name: &str) {
        self.links
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(n, _)| n != name);
        self.transports
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
        self.health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
    }

    /// Every link: name, then up (`Some(Ok)`), down with why, or not yet known.
    #[must_use]
    pub fn list(&self) -> Vec<(String, LinkState)> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
