//! Signals in the scan. A module's `VAR_INPUT`s and `VAR_OUTPUT`s are bound
//! by name (case-insensitive, as in ST) to the signals of an [`IoMap`]; the
//! [`SignalTable`] holds their values between the device links that poll
//! and write devices and the runtime that scans modules.
//!
//! - An input signal's value is what its device last read, or nothing when
//!   the device is down or has not answered yet.
//! - An output signal's *command* is what a module last computed, or its
//!   safe value: before any module has driven it, while its module is held
//!   or faulted, and when no module drives it at all.
//! - A module never computes on missing data: if any signal it reads has no
//!   value, it is held (not scanned) and its outputs go to their safe values
//!   until every input is back.
//! - A signal bound to another module's output ([`Binding::Module`]) has
//!   the value that module last published: nothing until its first scan,
//!   and nothing again while it is held or faulted, so the modules reading
//!   it are held in turn. Only that module drives it, nothing polls it,
//!   and a module may not read its own output.
//! - A signal bound to [`Binding::Sim`] has no device: an input holds the
//!   value [`SignalTable::set_sim`] last gave it (off / zero from the
//!   start, never missing), an output is what its module drives, zero
//!   once that stops.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use helmsman_iec::{Port, PortDir, Ty as StTy, Value as StValue};
use helmsman_io::text::Show;
use helmsman_io::{Binding, Dir, IoMap, MapError, Ty, Value};

#[derive(Debug, Clone)]
struct Sig {
    name: String,
    ty: Ty,
    dir: Dir,
    /// Inputs: the last good read, or what the source module published.
    value: Option<Value>,
    /// The module whose output this is ([`Binding::Module`]).
    source: Option<String>,
    unit: Option<String>,
    /// How it is shown (`min=`, `warn=`, ...); `None` when the map sets none.
    show: Option<Show>,
    /// A placeholder no device backs ([`Binding::Sim`]).
    sim: bool,
    /// Outputs: what the links write.
    command: Value,
    safe: Value,
    /// The last point error its link hit (a refused write or read), until
    /// the point next goes through.
    error: Option<String>,
    /// The device id (`box` for the box's own channels) and point a link
    /// polls or writes it at; `None` for module outputs and the box's own
    /// inputs (the calendar's).
    point: Option<(String, String)>,
    /// A force holds this input's value this scan ([`SignalTable::force_input`]).
    forced: bool,
}

/// Why an I/O map and its safe values cannot become a table.
#[derive(Debug, Clone, PartialEq)]
pub enum TableError {
    Map(MapError),
    /// Two signal names that differ only in case: ST could not tell them apart.
    SameName {
        a: String,
        b: String,
    },
    /// A safe value for something that is not an output signal.
    SafeNotOutput(String),
    /// A safe value of the wrong type.
    SafeType(String),
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Map(e) => e.fmt(f),
            Self::SameName { a, b } => write!(f, "signals {a} and {b} differ only in case"),
            Self::SafeNotOutput(n) => write!(f, "safe value for {n}, which is not an output signal"),
            Self::SafeType(n) => write!(f, "safe value for {n} has the wrong type"),
        }
    }
}

impl std::error::Error for TableError {}

/// Every signal's current value. Shared, behind a mutex, between the
/// runtime and the device links.
#[derive(Debug, Clone, Default)]
pub struct SignalTable {
    sigs: Vec<Sig>,
    /// Outputs driven by the box itself (the calendar), not by a module:
    /// signal index and who drives it.
    claims: BTreeMap<usize, String>,
    /// Which layout this is: bumped each time a reload replaces the table
    /// ([`SignalTable::carry_from`]), so a link holding indices into an
    /// older one knows to look its signals up again.
    epoch: u64,
}

const fn zero(ty: Ty) -> Value {
    match ty {
        Ty::Bool => Value::Bool(false),
        Ty::Int => Value::Int(0),
        Ty::Real => Value::Real(0.0),
    }
}

impl SignalTable {
    /// One entry per signal of `map`, in map order. Outputs start at their
    /// safe value: `safe[name]` if given, else off / zero.
    ///
    /// # Errors
    /// Every problem: the map's own ([`IoMap::validate`]), names equal but
    /// for case, and safe values that name no output or have the wrong type.
    pub fn new(map: &IoMap, safe: &BTreeMap<String, Value>) -> Result<Self, Vec<TableError>> {
        Self::with_points(map, safe, &mut helmsman_io::driver::parse_point_on)
    }

    /// [`SignalTable::new`], device points parsed by `parse`
    /// ([`IoMap::validate_with`]): how a box checks a map that names its
    /// WASM drivers ([`crate::drivers::Points`]).
    ///
    /// # Errors
    /// As [`SignalTable::new`].
    pub fn with_points(
        map: &IoMap,
        safe: &BTreeMap<String, Value>,
        parse: &mut dyn FnMut(
            &helmsman_io::Device,
            &str,
        ) -> Result<helmsman_io::PointInfo, helmsman_io::Error>,
    ) -> Result<Self, Vec<TableError>> {
        let mut errs: Vec<TableError> = map
            .validate_with(parse)
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(TableError::Map)
            .collect();
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for s in &map.signals {
            if let Some(prev) = seen.insert(s.name.to_ascii_uppercase(), &s.name)
                && prev != s.name
            {
                errs.push(TableError::SameName {
                    a: prev.into(),
                    b: s.name.clone(),
                });
            }
        }
        for (name, v) in safe {
            match map.signals.iter().find(|s| &s.name == name) {
                Some(s) if s.dir == Dir::Out => {
                    if v.ty() != s.ty || matches!(v, Value::Real(x) if !x.is_finite()) {
                        errs.push(TableError::SafeType(name.clone()));
                    }
                }
                _ => errs.push(TableError::SafeNotOutput(name.clone())),
            }
        }
        if !errs.is_empty() {
            return Err(errs);
        }
        let sigs = map
            .signals
            .iter()
            .map(|s| {
                let safe = safe.get(&s.name).copied().unwrap_or(zero(s.ty));
                Sig {
                    name: s.name.clone(),
                    ty: s.ty,
                    dir: s.dir,
                    value: (s.dir == Dir::In && s.binding == Binding::Sim).then(|| zero(s.ty)),
                    sim: s.binding == Binding::Sim,
                    source: match &s.binding {
                        Binding::Module { module } => Some(module.clone()),
                        _ => None,
                    },
                    unit: s.unit.clone(),
                    show: None,
                    command: safe,
                    safe,
                    error: None,
                    forced: false,
                    point: match &s.binding {
                        Binding::Device { device, point } => Some((device.clone(), point.clone())),
                        Binding::Local { channel } => Some((helmsman_io::text::BOX.into(), channel.clone())),
                        Binding::Module { .. } | Binding::Sim => None,
                        // No link serves `screen` (a reserved device id), so
                        // this only gives a tile an identity: moving a signal
                        // to another tile is a rebind across a map reload.
                        Binding::Screen { tile } => Some((helmsman_io::text::SCREEN.into(), tile.clone())),
                    },
                }
            })
            .collect();
        Ok(Self {
            sigs,
            claims: BTreeMap::new(),
            epoch: 0,
        })
    }

    /// Index of a signal, by name in any case.
    #[must_use]
    pub fn index(&self, name: &str) -> Option<usize> {
        self.sigs.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.sigs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sigs.is_empty()
    }

    /// What a module reading this signal sees: an input's last good read
    /// (`None` while its device is down), an output's command.
    #[must_use]
    pub fn value(&self, i: usize) -> Option<Value> {
        let s = self.sigs.get(i)?;
        match s.dir {
            Dir::In => s.value,
            Dir::Out => Some(s.command),
        }
    }

    /// An output's command; `None` for inputs and unknown indices.
    #[must_use]
    pub fn command(&self, i: usize) -> Option<Value> {
        self.sigs.get(i).filter(|s| s.dir == Dir::Out).map(|s| s.command)
    }

    /// An output's safe value; `None` for inputs and unknown indices.
    #[must_use]
    pub fn safe(&self, i: usize) -> Option<Value> {
        self.sigs.get(i).filter(|s| s.dir == Dir::Out).map(|s| s.safe)
    }

    /// A signal's engineering unit, if the map gives one.
    #[must_use]
    pub fn unit(&self, i: usize) -> Option<&str> {
        self.sigs.get(i)?.unit.as_deref()
    }

    /// How signal `i` is shown, if the map says (`min=`, `warn=`, ...).
    #[must_use]
    pub fn show(&self, i: usize) -> Option<Show> {
        self.sigs.get(i)?.show
    }

    /// Records how the map's signals are shown, by name; a signal not
    /// in `show` is shown as before.
    pub fn set_show(&mut self, show: &BTreeMap<String, Show>) {
        for s in &mut self.sigs {
            s.show = show.get(&s.name).copied();
        }
    }

    /// The module whose output signal `i` is, if it is one.
    #[must_use]
    pub fn source(&self, i: usize) -> Option<&str> {
        self.sigs.get(i)?.source.as_deref()
    }

    /// Records a read of an input signal; `None` marks it missing. A value
    /// of the wrong type, or a non-finite real, counts as missing too.
    /// Ignored for another module's output: only that module sets it.
    pub fn set_input(&mut self, i: usize, v: Option<Value>) {
        if let Some(s) = self
            .sigs
            .get_mut(i)
            .filter(|s| s.dir == Dir::In && s.source.is_none())
        {
            s.value = v.filter(|v| v.ty() == s.ty && !matches!(v, Value::Real(x) if !x.is_finite()));
        }
    }

    /// Writes a force over an input signal: [`SignalTable::set_input`], and
    /// the signal counts as forced until [`SignalTable::clear_forced`].
    /// Allocates nothing: the scan calls it.
    pub fn force_input(&mut self, i: usize, v: Option<Value>) {
        self.set_input(i, v);
        if let Some(s) = self
            .sigs
            .get_mut(i)
            .filter(|s| s.dir == Dir::In && s.source.is_none())
        {
            s.forced = true;
        }
    }

    /// Forgets every force marker, before the scan applies the current set.
    pub fn clear_forced(&mut self) {
        for s in &mut self.sigs {
            s.forced = false;
        }
    }

    /// Whether a force wrote signal `i` in the scan just applied.
    #[must_use]
    pub fn is_forced(&self, i: usize) -> bool {
        self.sigs.get(i).is_some_and(|s| s.forced)
    }

    /// Whether signal `i` is a placeholder no device backs.
    #[must_use]
    pub fn is_sim(&self, i: usize) -> bool {
        self.sigs.get(i).is_some_and(|s| s.sim)
    }

    /// Sets a sim input to `v`. Refused (`false`) for any other signal and
    /// for a value of the wrong type or a non-finite real.
    pub fn set_sim(&mut self, i: usize, v: Value) -> bool {
        match self.sigs.get_mut(i) {
            Some(s)
                if s.sim
                    && s.dir == Dir::In
                    && v.ty() == s.ty
                    && !matches!(v, Value::Real(x) if !x.is_finite()) =>
            {
                s.value = Some(v);
                true
            }
            _ => false,
        }
    }

    /// The last point error the signal's link hit (a write the device or
    /// driver refused, an input it would not read), or `None` once the
    /// point goes through again.
    #[must_use]
    pub fn point_error(&self, i: usize) -> Option<&str> {
        self.sigs.get(i)?.error.as_deref()
    }

    /// Records (or, with `None`, clears) a point error.
    pub fn set_point_error(&mut self, i: usize, e: Option<String>) {
        if let Some(s) = self.sigs.get_mut(i) {
            s.error = e;
        }
    }

    /// What a module's `VAR_OUTPUT` drives: an output's command, or the
    /// published value of a module-output signal.
    pub(crate) fn drive(&mut self, i: usize, v: Value) {
        if let Some(s) = self.sigs.get_mut(i) {
            match s.dir {
                Dir::Out => s.command = v,
                Dir::In if s.source.is_some() => s.value = Some(v),
                Dir::In => {}
            }
        }
    }

    /// The driving module stopped: an output goes to its safe value, a
    /// module-output signal goes missing.
    pub(crate) fn make_safe(&mut self, i: usize) {
        if let Some(s) = self.sigs.get_mut(i) {
            match s.dir {
                Dir::Out => s.command = s.safe,
                Dir::In if s.source.is_some() => s.value = None,
                Dir::In => {}
            }
        }
    }

    /// Adds an input signal the box provides itself (no device link reads
    /// it), after every existing signal; it has no value until set.
    ///
    /// # Errors
    /// [`TableError::SameName`] if a signal of that name, in any case,
    /// exists.
    pub fn add_box_input(&mut self, name: &str, ty: Ty) -> Result<usize, TableError> {
        if let Some(i) = self.index(name) {
            return Err(TableError::SameName {
                a: self.sigs[i].name.clone(),
                b: name.into(),
            });
        }
        self.sigs.push(Sig {
            name: name.into(),
            ty,
            dir: Dir::In,
            value: None,
            command: zero(ty),
            safe: zero(ty),
            source: None,
            unit: None,
            show: None,
            sim: false,
            error: None,
            point: None,
            forced: false,
        });
        Ok(self.sigs.len() - 1)
    }

    /// A signal's name, as the map spells it.
    #[must_use]
    pub fn name(&self, i: usize) -> Option<&str> {
        self.sigs.get(i).map(|s| s.name.as_str())
    }

    /// Back to how [`SignalTable::new`] left it: every input missing,
    /// every output at its safe value. Claims stay.
    pub(crate) fn reset(&mut self) {
        for s in &mut self.sigs {
            s.value = s.sim.then(|| zero(s.ty)).filter(|_| s.dir == Dir::In);
            s.command = s.safe;
            s.error = None;
        }
    }

    /// A signal's direction and type.
    #[must_use]
    pub fn signal(&self, i: usize) -> Option<(Dir, Ty)> {
        self.sigs.get(i).map(|s| (s.dir, s.ty))
    }

    /// Marks output `i` as driven by `writer` rather than by a module; a
    /// module binding a `VAR_OUTPUT` to it is then refused.
    pub(crate) fn claim(&mut self, i: usize, writer: &str) {
        if self.sigs.get(i).is_some_and(|s| s.dir == Dir::Out) {
            self.claims.insert(i, writer.into());
        }
    }

    /// Who other than a module drives output `i`, if anyone.
    #[must_use]
    pub fn writer(&self, i: usize) -> Option<&str> {
        self.claims.get(&i).map(String::as_str)
    }

    /// The device id (`box` for the box's own channels, `screen` for an
    /// andon tile, which no link serves) and point signal `i` is polled or
    /// written at; `None` for a module output or one of the box's own
    /// inputs.
    #[must_use]
    pub fn point(&self, i: usize) -> Option<(&str, &str)> {
        self.sigs
            .get(i)?
            .point
            .as_ref()
            .map(|(d, p)| (d.as_str(), p.as_str()))
    }

    /// Which layout this table is (see [`SignalTable::carry_from`]).
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Whether signal `i` here and signal `j` of `old` are the same
    /// signal: name, type, direction and binding (device and point, the
    /// module it carries, or neither) all equal.
    fn same_signal(&self, i: usize, old: &Self, j: usize) -> bool {
        let (a, b) = (&self.sigs[i], &old.sigs[j]);
        a.name == b.name
            && a.ty == b.ty
            && a.dir == b.dir
            && a.source == b.source
            && a.point == b.point
            && a.sim == b.sim
    }

    /// Makes this freshly built table (a new I/O map and calendar) the
    /// successor of `old`, the one the box runs: every signal that is the
    /// same signal in both (name, type, direction and binding unchanged)
    /// keeps its value, its command and its point error, so nothing that
    /// did not change glitches; every other signal starts as
    /// [`SignalTable::new`] leaves it (inputs missing, outputs at their safe
    /// value). Safe values, units and claims are this table's. The epoch
    /// is one past `old`'s. Returns, per signal of this table, the index
    /// of the same signal in `old`.
    pub fn carry_from(&mut self, old: &Self) -> Vec<Option<usize>> {
        self.epoch = old.epoch.wrapping_add(1);
        let mut from = Vec::with_capacity(self.sigs.len());
        for i in 0..self.sigs.len() {
            let j = old
                .index(&self.sigs[i].name)
                .filter(|&j| self.same_signal(i, old, j));
            if let Some(j) = j {
                let o = &old.sigs[j];
                let s = &mut self.sigs[i];
                s.value = o.value;
                s.command = o.command;
                s.error.clone_from(&o.error);
            }
            from.push(j);
        }
        from
    }

    /// Outputs not driven by any of `driven` (a module's output signal) nor
    /// claimed by the box, and module-output signals no module drives:
    /// what a reload sends to safe. Indices.
    pub(crate) fn undriven(&self, driven: &[usize]) -> Vec<usize> {
        (0..self.sigs.len())
            .filter(|i| !driven.contains(i))
            .filter(|&i| {
                let s = &self.sigs[i];
                (s.dir == Dir::Out && !self.claims.contains_key(&i)) || s.source.is_some()
            })
            .collect()
    }
}

/// A module port bound to a signal.
#[derive(Debug, Clone)]
pub(crate) struct PortBinding {
    pub port: String,
    pub dir: PortDir,
    pub ty: StTy,
    pub signal: usize,
    /// A BOOL `VAR_INPUT X_OK` with no signal of its own: it reads whether
    /// signal `X` (`signal`) has a value, and the module handles the loss
    /// itself ([`watched`]).
    pub ok: bool,
}

/// The suffix of a health input: `X_OK` reads whether `X` has a value.
pub(crate) const OK_SUFFIX: &str = "_OK";

/// Whether input `b` of `ports` has a health input watching it: a module
/// that declares `X_OK` handles `X` going missing itself, so a missing `X`
/// keeps its last value instead of holding the module.
pub(crate) fn watched(b: &PortBinding, ports: &[PortBinding]) -> bool {
    !b.ok && ports.iter().any(|o| o.ok && o.signal == b.signal)
}

/// Why a module's ports do not fit the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    UnknownSignal(String),
    /// A `VAR_OUTPUT` with no signal of its name: said as an output, so
    /// the engineer does not look for an input that is not there.
    UnknownOutput(String),
    /// A `VAR_OUTPUT` bound to an input signal (including another module's
    /// output).
    DrivesInput(String),
    /// A `VAR_INPUT` bound to the module's own output.
    ReadsOwnOutput(String),
    /// The port's ST type cannot carry the signal's type.
    Type {
        port: String,
        signal: Ty,
        st: StTy,
    },
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSignal(p) => write!(f, "port {p}: no signal of that name"),
            Self::UnknownOutput(p) => write!(f, "output port {p}: no signal of that name"),
            Self::DrivesInput(p) => write!(f, "port {p}: a VAR_OUTPUT cannot drive an input signal"),
            Self::ReadsOwnOutput(p) => write!(f, "port {p}: a module cannot read its own output"),
            Self::Type { port, signal, st } => {
                write!(f, "port {port}: {st} cannot carry a {signal:?} signal")
            }
        }
    }
}

/// Whether a port of ST type `st` facing `dir` can carry signal type `ty`.
/// Integers cross as `i64`, so outputs wider than that are refused; inputs
/// are range-checked on every scan instead.
fn carries(st: StTy, dir: PortDir, ty: Ty) -> bool {
    match ty {
        Ty::Bool => st == StTy::Bool,
        Ty::Real => st.is_real(),
        Ty::Int => {
            st.is_integral()
                && st != StTy::Bool
                && (dir == PortDir::Input || !matches!(st, StTy::ULInt | StTy::LWord))
        }
    }
}

/// Binds `module`'s ports to the table.
pub(crate) fn bind(module: &str, ports: &[Port], table: &SignalTable) -> (Vec<PortBinding>, Vec<BindError>) {
    let mut out = Vec::new();
    let mut errs = Vec::new();
    for p in ports {
        let Some(i) = table.index(&p.name) else {
            // `X_OK`, BOOL, in: the health of input `X`.
            if let Some(x) = p
                .name
                .strip_suffix(OK_SUFFIX)
                .filter(|_| p.dir == PortDir::Input && p.ty == StTy::Bool)
                .and_then(|x| table.index(x))
                .filter(|&x| table.sigs[x].dir == Dir::In || table.sigs[x].source.is_some())
            {
                out.push(PortBinding {
                    port: p.name.clone(),
                    dir: p.dir,
                    ty: p.ty,
                    signal: x,
                    ok: true,
                });
                continue;
            }
            errs.push(if p.dir == PortDir::Output {
                BindError::UnknownOutput(p.name.clone())
            } else {
                BindError::UnknownSignal(p.name.clone())
            });
            continue;
        };
        let s = &table.sigs[i];
        let own = s.source.as_deref() == Some(module);
        if p.dir == PortDir::Output && s.dir == Dir::In && !own {
            errs.push(BindError::DrivesInput(p.name.clone()));
            continue;
        }
        if p.dir == PortDir::Input && own {
            errs.push(BindError::ReadsOwnOutput(p.name.clone()));
            continue;
        }
        if !carries(p.ty, p.dir, s.ty) {
            errs.push(BindError::Type {
                port: p.name.clone(),
                signal: s.ty,
                st: p.ty,
            });
            continue;
        }
        out.push(PortBinding {
            port: p.name.clone(),
            dir: p.dir,
            ty: p.ty,
            signal: i,
            ok: false,
        });
    }
    (out, errs)
}

pub(crate) fn to_st(v: Value) -> StValue {
    match v {
        Value::Bool(b) => StValue::Bool(b),
        Value::Int(n) => StValue::Int(i128::from(n)),
        Value::Real(x) => StValue::Real(x),
    }
}

/// An ST output value as a signal value; `None` if it cannot be carried
/// (an integer past `i64`, a non-finite real).
pub(crate) fn from_st(v: StValue, ty: Ty) -> Option<Value> {
    match (v, ty) {
        (StValue::Bool(b), Ty::Bool) => Some(Value::Bool(b)),
        (StValue::Int(n), Ty::Int) => i64::try_from(n).ok().map(Value::Int),
        (StValue::Real(x), Ty::Real) if x.is_finite() => Some(Value::Real(x)),
        _ => None,
    }
}

/// One signal a link polls or writes.
pub(crate) struct Polled {
    pub signal: usize,
    pub addr: String,
    pub dir: Dir,
    pub poll: Option<Duration>,
}

/// Signals bound to devices, grouped by device id (`None` for the box's
/// own channels), with their addresses. Module outputs and screen tiles
/// are no device's: nothing polls or writes them.
pub(crate) fn by_device(map: &IoMap) -> BTreeMap<Option<String>, Vec<Polled>> {
    let mut groups: BTreeMap<Option<String>, Vec<Polled>> = BTreeMap::new();
    for (i, s) in map.signals.iter().enumerate() {
        let (dev, addr) = match &s.binding {
            Binding::Device { device, point } => (Some(device.clone()), point.clone()),
            Binding::Local { channel } => (None, channel.clone()),
            Binding::Module { .. } | Binding::Screen { .. } | Binding::Sim => continue,
        };
        groups.entry(dev).or_default().push(Polled {
            signal: i,
            addr,
            dir: s.dir,
            poll: s.poll,
        });
    }
    groups
}
