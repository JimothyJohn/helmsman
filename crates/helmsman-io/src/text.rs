//! The I/O map as a text file, one declaration per line:
//!
//! ```text
//! # remote I/O block on the bench
//! device rio modbus-tcp 192.168.3.50:502 unit=1 timeout_ms=200 poll_ms=50
//! in  start  bool rio di:1
//! in  level  int  rio hr:5:i16  unit=mm poll_ms=500
//! out motor  bool rio coil:0
//! out lamp   bool box do:0  safe=true
//! in  rate   real module conveyor  unit=m/s
//! out line1  int  screen line1  safe=0
//! ```
//!
//! `device ID DRIVER ENDPOINT [KEY=VALUE ...]` declares a device the box
//! masters; the params are the driver's. DRIVER may be `device:NAME`, a
//! device profile (`NAME.device`, [`crate::profile_driver`]): the box then
//! picks the protocol, the signals bind channels (`ch:DI-04`), and the
//! params are `poll_ms` and `DRIVER.KEY=VALUE` for one of the profile's
//! transports. ENDPOINT is `host[:port]`, a
//! serial port's path, or an identity resolved when the driver connects
//! (`mac=00-90-e8-7e-af-be`, `cip=991:515[:serial]`; [`crate::resolve`]). `in`/`out NAME TYPE DEVICE POINT`
//! declares a signal (`bool`, `int` or `real`) bound to a point in that
//! device's address syntax; the device `box` is the box's own channels
//! (`do:N`, `di:N`, `i2c:BUS:ADDR:REG[:FMT]`; see [`crate::board`]). `in NAME TYPE module MODULE` is another module's
//! output: the `VAR_OUTPUT` called NAME in module MODULE, which any other
//! module may read as a `VAR_INPUT` called NAME. `out NAME TYPE screen
//! TILE` is a tile of the box's floor screen: an output no device takes,
//! which the screen layout shows (see `helmsman_plc::screen`).
//! `in`/`out NAME TYPE sim [unit=U]` is a placeholder point no device backs:
//! its value lives in memory (an `in` is set through the API, an `out` is
//! what its module writes), and it takes no address and no option but
//! `unit=` and the display options below.
//!
//! After the binding, in any order, each at most once:
//! - `unit=U`: the engineering unit (1..=16 printable characters);
//! - `min=X max=Y` (`int` and `real`): the range a display draws, in the
//!   signal's unit; each may be given alone, and min is below max;
//! - `warn=LO..HI` and `alarm=LO..HI` (`int` and `real`): the limits past
//!   which a display shows a warning or an alarm; either side may be empty
//!   (`warn=..80` is a high limit only), not both, and the set ones rise
//!   from the low alarm through the low warning and the high warning to
//!   the high alarm (equal is allowed);
//! - `decimals=N` (`int` and `real`): how many decimals to show, 0 to 3.
//!   The runtime does nothing with these; `GET /api/signals` serves them;
//! - `poll_ms=N` (`in` on a device or `box` only): read this signal every
//!   N ms (1..=60000) instead of at the device's `poll_ms`;
//! - `wired=VENDOR/MODEL` (a signal on a device or `box` only): the
//!   sensor or actuator wired to this point, by its folder in the device
//!   library (`ifm/if6123` is `devices/ifm/if6123` there). The runtime
//!   does nothing with it; it is for people and the agent, who read what
//!   the thing on the point is and what its signal means from the
//!   library's record;
//! - `safe=VALUE` (`out` only): what the output is driven to whenever no
//!   healthy module drives it (default off / zero).
//!
//! `share NAME TYPE TABLE:ADDR[:FMT]` is for a Skipper (the edge node,
//! docs/EDGE.md "Sharing values"): the program variable NAME is served on
//! the node's own Modbus TCP tables for other controllers to read, and to
//! write where the program takes it as an input. A box reads and keeps the
//! line (it is not refused, so one map file serves a project that has a
//! Skipper in it) and serves nothing: a box has no Modbus server. The line
//! is checked for its syntax only ([`Share`]); the node checks the rest.
//!
//! `#` starts a comment. Tokens are separated by spaces or tabs; nothing is
//! quoted, so no token contains either. Maps written before units and
//! poll rates read the same as ever; `box` and `module` are reserved
//! device ids, as are `screen` and `sim`.
//!
//! [`parse`] checks only the syntax; [`crate::IoMap::validate`] checks the
//! map.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use crate::model::{Binding, Device, Dir, IoMap, MAX_UNIT, Signal, Ty, Value, unit_ok};

/// The device name for the box's own channels.
pub const BOX: &str = "box";
/// The device name for another module's outputs.
pub const MODULE: &str = "module";
/// The device name for the box's floor screen.
pub const SCREEN: &str = "screen";

/// The device word of a placeholder point no device backs.
pub const SIM: &str = "sim";

/// One `share` line: a value a Skipper serves on its Modbus TCP tables.
/// A box keeps it as written and does nothing with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    pub name: String,
    pub ty: Ty,
    /// `TABLE:ADDR[:FMT]` as written: `hr:0`, `coil:3`, `ir:4:f32`.
    pub address: String,
    /// What follows the address, as written: `locked`, `unit=g`,
    /// `min=50` (the Skipper reads them; a box keeps them).
    pub options: Vec<String>,
}

/// The formats a share's register may have, as a modbus-tcp point's do.
const SHARE_FMTS: [&str; 8] = ["u16", "i16", "u32", "u32sw", "i32", "i32sw", "f32", "f32sw"];

/// `share NAME TYPE TABLE:ADDR[:FMT] [locked] [unit=.. min=.. ..]`, kept
/// as written. The Skipper judges the options' values; here only their
/// words are known.
fn share_line(name: &str, t: &str, address: &str, options: &[&str], out: &mut MapFile) -> Result<(), String> {
    if !is_ident(name) {
        return Err(format!("share name {name:?}: an identifier"));
    }
    let ty = ty(t).ok_or_else(|| format!("type {t:?}: bool, int or real"))?;
    share_address_ok(ty, address)?;
    if out.shares.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
        return Err(format!("{name}: shared twice"));
    }
    for word in options {
        let known = *word == "locked"
            || word
                .split_once('=')
                .is_some_and(|(k, _)| matches!(k, "unit" | "min" | "max" | "warn" | "alarm" | "decimals"));
        if !known {
            return Err(format!(
                "share: want share NAME TYPE TABLE:ADDR[:FMT] and after it only locked, unit=, min=, max=, warn=, alarm= or decimals=; {name} has {word:?}"
            ));
        }
    }
    out.shares.push(Share {
        name: name.into(),
        ty,
        address: address.into(),
        options: options.iter().map(|w| (*w).to_string()).collect(),
    });
    Ok(())
}

/// A share's `TABLE:ADDR[:FMT]` for its type: `di` or `coil` for a bool,
/// `ir` or `hr` for an int or a real; an address 0 to 65535; a format only
/// on a register, `f32` or `f32sw` exactly when the type is real.
fn share_address_ok(ty: Ty, address: &str) -> Result<(), String> {
    let mut parts = address.split(':');
    let table = parts.next().unwrap_or_default();
    let addr = parts.next().unwrap_or_default();
    let fmt = parts.next();
    let want: &[&str] = if ty == Ty::Bool {
        &["di", "coil"]
    } else {
        &["ir", "hr"]
    };
    if !want.contains(&table) {
        return Err(format!(
            "share {address:?}: a {} goes in {}",
            if ty == Ty::Bool { "bool" } else { "int or real" },
            want.join(" or ")
        ));
    }
    if addr.is_empty()
        || addr.len() > 5
        || !addr.bytes().all(|b| b.is_ascii_digit())
        || addr.parse::<u16>().is_err()
    {
        return Err(format!("share {address:?}: ADDR is a number, 0 to 65535"));
    }
    if parts.next().is_some() {
        return Err(format!("share {address:?}: too many fields"));
    }
    match (ty, fmt) {
        (Ty::Bool | Ty::Int, None) | (Ty::Real, Some("f32" | "f32sw")) => Ok(()),
        (Ty::Bool, Some(_)) => Err(format!(
            "share {address:?}: a coil or discrete input takes no format"
        )),
        (Ty::Real, _) => Err(format!("share {address:?}: a real is f32 or f32sw")),
        (Ty::Int, Some(f)) if SHARE_FMTS.contains(&f) && !f.starts_with("f32") => Ok(()),
        (Ty::Int, Some(_)) => Err(format!(
            "share {address:?}: an int's format is one of u16 i16 u32 u32sw i32 i32sw"
        )),
    }
}

/// A parsed map file: the map, the declared safe values, and what is
/// wired to which signal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapFile {
    pub map: IoMap,
    pub safe: BTreeMap<String, Value>,
    /// Signal name to the `wired=` library folder (`vendor/model`).
    pub wired: BTreeMap<String, String>,
    /// Signal name to how it is shown (`min=`, `max=`, `warn=`, `alarm=`,
    /// `decimals=`); a signal that sets none has no entry.
    pub show: BTreeMap<String, Show>,
    /// The `share` lines, in the order written (a Skipper's; see [`Share`]).
    pub shares: Vec<Share>,
}

/// How a signal is shown, in its engineering unit: the display range, the
/// warning and alarm limits and the decimals. Each is optional.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Show {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub lo_warn: Option<f64>,
    pub hi_warn: Option<f64>,
    pub lo_alarm: Option<f64>,
    pub hi_alarm: Option<f64>,
    /// How many decimals to show, 0 to 3.
    pub decimals: Option<u8>,
}

/// The display options of one signal line as written, each key once.
#[derive(Default)]
struct ShowOpts {
    min: Option<f64>,
    max: Option<f64>,
    warn: Option<(Option<f64>, Option<f64>)>,
    alarm: Option<(Option<f64>, Option<f64>)>,
    decimals: Option<u8>,
}

impl ShowOpts {
    /// Reads `k=v` if `k` is a display key. `Ok(false)` says it is not one.
    fn take(&mut self, name: &str, ty: Ty, k: &str, v: &str) -> Result<bool, String> {
        if !matches!(k, "min" | "max" | "warn" | "alarm" | "decimals") {
            return Ok(false);
        }
        let at = |why: String| format!("{name}: {why}");
        if ty == Ty::Bool {
            return Err(at(format!(
                "{k}= does not apply: a bool point has no range or limits to show (min, max, warn, alarm and decimals are for int and real points)"
            )));
        }
        let number = |v: &str| {
            v.parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| at(format!("{k}={v}: not a number")))
        };
        let first = |r: Result<(), String>| r.map_err(&at);
        match k {
            "min" => first(once(&mut self.min, k, number(v)?)),
            "max" => first(once(&mut self.max, k, number(v)?)),
            "decimals" => {
                let d = v
                    .parse::<u8>()
                    .ok()
                    .filter(|d| *d <= 3 && v.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or_else(|| at(format!("decimals={v}: expected 0 to 3")))?;
                first(once(&mut self.decimals, k, d))
            }
            _ => {
                let bad = || {
                    at(format!(
                        "{k}={v}: expected LOW..HIGH in the signal's unit; either side may be empty ({k}=..80, {k}=5..) but not both"
                    ))
                };
                let (lo, hi) = v.split_once("..").ok_or_else(bad)?;
                if lo.is_empty() && hi.is_empty() {
                    return Err(bad());
                }
                let side = |w: &str| {
                    if w.is_empty() {
                        Ok(None)
                    } else {
                        number(w).map(Some)
                    }
                };
                let pair = (side(lo)?, side(hi)?);
                if k == "warn" {
                    first(once(&mut self.warn, k, pair))
                } else {
                    first(once(&mut self.alarm, k, pair))
                }
            }
        }?;
        Ok(true)
    }

    /// The checked whole: the range rises, and the limits rise from the
    /// low alarm to the high alarm.
    fn finish(self, name: &str) -> Result<Show, String> {
        let (lo_warn, hi_warn) = self.warn.unwrap_or_default();
        let (lo_alarm, hi_alarm) = self.alarm.unwrap_or_default();
        if let (Some(a), Some(b)) = (self.min, self.max)
            && a >= b
        {
            return Err(format!(
                "{name}: min={a} is not below max={b}: the display range runs from min up to max"
            ));
        }
        let chain = [
            ("the low alarm", lo_alarm),
            ("the low warning", lo_warn),
            ("the high warning", hi_warn),
            ("the high alarm", hi_alarm),
        ];
        let mut last: Option<(&str, f64)> = None;
        for (what, x) in chain {
            let Some(x) = x else { continue };
            if let Some((before, y)) = last
                && y > x
            {
                return Err(format!(
                    "{name}: {before} ({y}) is above {what} ({x}): the limits go low alarm, low warning, high warning, high alarm, each at or above the one before"
                ));
            }
            last = Some((what, x));
        }
        Ok(Show {
            min: self.min,
            max: self.max,
            lo_warn,
            hi_warn,
            lo_alarm,
            hi_alarm,
            decimals: self.decimals,
        })
    }
}

/// Longest part of a `wired=` folder, as the device library names them.
pub const MAX_WIRED_PART: usize = 64;

/// A `wired=` value: `vendor/model`, each part as the device library
/// names its folders (`a-z 0-9 . _ -`, starting with a letter or digit,
/// at most [`MAX_WIRED_PART`]), with no `..`.
#[must_use]
pub fn wired_ok(v: &str) -> bool {
    let part = |p: &str| {
        (1..=MAX_WIRED_PART).contains(&p.len())
            && p.bytes()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && p.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
            && !p.contains("..")
    };
    v.split_once('/')
        .is_some_and(|(vendor, model)| part(vendor) && part(model))
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn ty(s: &str) -> Option<Ty> {
    match s {
        "bool" => Some(Ty::Bool),
        "int" => Some(Ty::Int),
        "real" => Some(Ty::Real),
        _ => None,
    }
}

fn value(ty: Ty, s: &str) -> Option<Value> {
    match ty {
        Ty::Bool => match s {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        Ty::Int => s.parse().ok().map(Value::Int),
        Ty::Real => s.parse::<f64>().ok().filter(|x| x.is_finite()).map(Value::Real),
    }
}

/// Only printable ASCII: a token ends up in logs and error messages.
fn printable(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_graphic())
}

/// Parses a map file.
///
/// # Errors
/// Every bad line, as `(line number from 1, why)`.
pub fn parse(src: &str) -> Result<MapFile, Vec<(usize, String)>> {
    let mut out = MapFile::default();
    let mut errs = Vec::new();
    for (n, raw) in src.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default();
        let words: Vec<&str> = line.split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            continue;
        }
        if let Err(e) = declaration(&words, &mut out) {
            errs.push((n + 1, e));
        }
    }
    if errs.is_empty() { Ok(out) } else { Err(errs) }
}

fn declaration(words: &[&str], out: &mut MapFile) -> Result<(), String> {
    if let Some(w) = words.iter().find(|w| !printable(w)) {
        return Err(format!("{w:?}: only printable ASCII"));
    }
    match words {
        ["device", id, driver, endpoint, params @ ..] => {
            if !is_ident(id) || [BOX, MODULE, SCREEN, SIM].contains(id) {
                return Err(format!(
                    "device id {id:?}: an identifier other than {BOX}, {MODULE}, {SCREEN} and {SIM}"
                ));
            }
            let mut map = BTreeMap::new();
            for p in params {
                let (k, v) = p
                    .split_once('=')
                    .filter(|(k, _)| !k.is_empty())
                    .ok_or_else(|| format!("{p:?}: expected KEY=VALUE"))?;
                if map.insert(k.to_string(), v.to_string()).is_some() {
                    return Err(format!("{k} given twice"));
                }
            }
            out.map.devices.push(Device {
                id: (*id).into(),
                driver: (*driver).into(),
                endpoint: (*endpoint).into(),
                params: map,
            });
            Ok(())
        }
        ["share", name, t, address, options @ ..] => share_line(name, t, address, options, out),
        [dir @ ("in" | "out"), name, t, SIM, rest @ ..] => sim_point(dir, name, t, rest, out),
        [dir @ ("in" | "out"), name, t, device, point, rest @ ..] => {
            let dir = if *dir == "in" { Dir::In } else { Dir::Out };
            let ty = ty(t).ok_or_else(|| format!("type {t:?}: bool, int or real"))?;
            let binding = binding(device, point);
            let (mut unit, mut poll, mut safe, mut wired) = (None, None, None, None);
            let mut show = ShowOpts::default();
            for opt in rest {
                let (k, v) = opt.split_once('=').unwrap_or((opt, ""));
                match k {
                    "unit" => {
                        if !unit_ok(v) {
                            return Err(format!("unit={v}: 1..={MAX_UNIT} printable characters"));
                        }
                        once(&mut unit, k, v.to_string())?;
                    }
                    "poll_ms" => {
                        if dir == Dir::Out || *device == MODULE || *device == SCREEN {
                            return Err("poll_ms: only an in signal on a device or box is polled".into());
                        }
                        let ms = v
                            .parse::<u64>()
                            .ok()
                            .filter(|ms| (1..=60_000).contains(ms) && v.bytes().all(|b| b.is_ascii_digit()))
                            .ok_or_else(|| format!("poll_ms={v}: expected 1..=60000"))?;
                        once(&mut poll, k, Duration::from_millis(ms))?;
                    }
                    "safe" => {
                        if dir == Dir::In {
                            return Err("only an out signal has a safe value".into());
                        }
                        let x = value(ty, v)
                            .ok_or_else(|| format!("{opt:?}: expected safe=VALUE of type {t}"))?;
                        once(&mut safe, k, x)?;
                    }
                    "wired" => once(&mut wired, k, wired_option(device, v)?)?,
                    _ => {
                        if !show.take(name, ty, k, v)? {
                            return Err(format!(
                                "{opt:?}: expected unit=, poll_ms=, safe=, wired=, min=, max=, warn=, alarm= or decimals="
                            ));
                        }
                    }
                }
            }
            let show = show.finish(name)?;
            if show != Show::default() {
                out.show.insert((*name).into(), show);
            }
            if let Some(x) = safe {
                out.safe.insert((*name).into(), x);
            }
            if let Some(w) = wired {
                out.wired.insert((*name).into(), w);
            }
            out.map.signals.push(Signal {
                name: (*name).into(),
                ty,
                dir,
                binding,
                unit,
                poll,
            });
            Ok(())
        }
        [w, ..] if matches!(*w, "device" | "in" | "out") => Err(format!("{w}: too few words")),
        ["share", ..] => Err("share: want share NAME TYPE TABLE:ADDR[:FMT]".into()),
        [w, ..] => Err(format!("{w:?}: expected device, in, out or share")),
        [] => Ok(()),
    }
}

/// `in|out NAME TYPE sim [unit=U ...]`: a placeholder no device backs.
fn sim_point(dir: &str, name: &str, t: &str, rest: &[&str], out: &mut MapFile) -> Result<(), String> {
    let dir = if dir == "in" { Dir::In } else { Dir::Out };
    let ty = ty(t).ok_or_else(|| format!("type {t:?}: bool, int or real"))?;
    let mut unit = None;
    let mut show = ShowOpts::default();
    for opt in rest {
        match opt.split_once('=') {
            Some(("unit", v)) => {
                if !unit_ok(v) {
                    return Err(format!("unit={v}: 1..={MAX_UNIT} printable characters"));
                }
                once(&mut unit, "unit", v.to_string())?;
            }
            Some((k @ ("poll_ms" | "safe" | "wired"), _)) => {
                return Err(format!("{k}: means nothing on a {SIM} point, no device backs it"));
            }
            Some((k, v)) if show.take(name, ty, k, v)? => {}
            _ => {
                return Err(format!(
                    "{opt:?}: a {SIM} point takes no address; its options are unit=, min=, max=, warn=, alarm= and decimals="
                ));
            }
        }
    }
    let show = show.finish(name)?;
    if show != Show::default() {
        out.show.insert(name.into(), show);
    }
    out.map.signals.push(Signal {
        name: name.into(),
        ty,
        dir,
        binding: Binding::Sim,
        unit,
        poll: None,
    });
    Ok(())
}

/// What a signal line's device and point words bind it to.
fn binding(device: &str, point: &str) -> Binding {
    match device {
        BOX => Binding::Local {
            channel: point.into(),
        },
        MODULE => Binding::Module { module: point.into() },
        SCREEN => Binding::Screen { tile: point.into() },
        _ => Binding::Device {
            device: device.into(),
            point: point.into(),
        },
    }
}

/// A `wired=` option's value on a signal of `device`, checked.
fn wired_option(device: &str, v: &str) -> Result<String, String> {
    if device == MODULE || device == SCREEN {
        return Err("wired: only a signal on a device or box has something wired to it".into());
    }
    if !wired_ok(v) {
        return Err(format!(
            "wired={v}: expected VENDOR/MODEL, a folder of the device library (a-z 0-9 . _ -)"
        ));
    }
    Ok(v.to_string())
}

fn once<T>(slot: &mut Option<T>, key: &str, v: T) -> Result<(), String> {
    if slot.replace(v).is_some() {
        return Err(format!("{key} given twice"));
    }
    Ok(())
}

/// Writes a map file that [`parse`] reads back as `file`.
#[must_use]
pub fn render(file: &MapFile) -> String {
    let mut s = String::new();
    for d in &file.map.devices {
        let _ = write!(s, "device {} {} {}", d.id, d.driver, d.endpoint);
        for (k, v) in &d.params {
            let _ = write!(s, " {k}={v}");
        }
        s.push('\n');
    }
    for sig in &file.map.signals {
        let dir = if sig.dir == Dir::In { "in" } else { "out" };
        let ty = match sig.ty {
            Ty::Bool => "bool",
            Ty::Int => "int",
            Ty::Real => "real",
        };
        let (dev, point) = match &sig.binding {
            Binding::Device { device, point } => (device.as_str(), point.as_str()),
            Binding::Local { channel } => (BOX, channel.as_str()),
            Binding::Module { module } => (MODULE, module.as_str()),
            Binding::Screen { tile } => (SCREEN, tile.as_str()),
            Binding::Sim => (SIM, ""),
        };
        let _ = write!(s, "{dir} {} {ty} {dev}", sig.name);
        if !point.is_empty() {
            let _ = write!(s, " {point}");
        }
        match file.safe.get(&sig.name) {
            Some(Value::Bool(b)) => {
                let _ = write!(s, " safe={b}");
            }
            Some(Value::Int(n)) => {
                let _ = write!(s, " safe={n}");
            }
            Some(Value::Real(x)) => {
                let _ = write!(s, " safe={x:?}");
            }
            None => {}
        }
        if let Some(u) = &sig.unit {
            let _ = write!(s, " unit={u}");
        }
        if let Some(sh) = file.show.get(&sig.name) {
            for (k, x) in [("min", sh.min), ("max", sh.max)] {
                if let Some(x) = x {
                    let _ = write!(s, " {k}={x}");
                }
            }
            for (k, lo, hi) in [
                ("warn", sh.lo_warn, sh.hi_warn),
                ("alarm", sh.lo_alarm, sh.hi_alarm),
            ] {
                if lo.is_some() || hi.is_some() {
                    let _ = write!(s, " {k}=");
                    if let Some(x) = lo {
                        let _ = write!(s, "{x}");
                    }
                    s.push_str("..");
                    if let Some(x) = hi {
                        let _ = write!(s, "{x}");
                    }
                }
            }
            if let Some(d) = sh.decimals {
                let _ = write!(s, " decimals={d}");
            }
        }
        if let Some(p) = sig.poll {
            let _ = write!(s, " poll_ms={}", p.as_millis());
        }
        if let Some(w) = file.wired.get(&sig.name) {
            let _ = write!(s, " wired={w}");
        }
        s.push('\n');
    }
    for sh in &file.shares {
        let ty = match sh.ty {
            Ty::Bool => "bool",
            Ty::Int => "int",
            Ty::Real => "real",
        };
        let _ = write!(s, "share {} {ty} {}", sh.name, sh.address);
        for word in &sh.options {
            let _ = write!(s, " {word}");
        }
        s.push('\n');
    }
    s
}
