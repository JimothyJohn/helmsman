//! The I/O list a deploy sends a Skipper (Nick, 2026-11-24: Deploy failed
//! with `driver "device:moxa-iologik-e1213": a node drives modbus-tcp and
//! enip-io devices` after Scan and add had put the E1213 in the project).
//!
//! A box finds a device by its profile (`device X device:STEM cip=...`):
//! it reads the profile, picks a transport and finds the unit on the
//! network by its identity. A Skipper does none of that: it runs
//! `modbus-tcp` and `enip-io` lines with an IPv4 address and the
//! transport's own point addresses. So the map a deploy sends is made
//! here, from two things:
//!
//! - **The Skipper's own list, kept whole.** Its devices already answer it
//!   and its program may use their points. A project device at the address
//!   of one of them is that device, under the project's name; a project
//!   point on the same channel of it replaces the Skipper's point's name,
//!   and the Skipper's other points follow the project's device. A project
//!   device of the Skipper's name at another address is left to the
//!   Skipper's line, and its points with it.
//! - **The project's `io.map` on top**, each device the Skipper can run:
//!   a `device:STEM` line becomes the first of the profile's transports a
//!   Skipper drives, at the address its endpoint names (a host, or an
//!   identity the last scan found), with that transport's params; each
//!   `ch:NAME` point becomes that transport's address for the channel.
//!   `sim` points are kept. A point the Skipper's list already names is
//!   the Skipper's.
//!
//! What cannot be made is refused, by device, in words, before anything
//! is sent: a deploy that would fail on the Skipper fails here instead,
//! saying what to do.

use std::collections::{BTreeMap, BTreeSet};

use helmsman_project::iomap::{self, MapDevice, MapSignal};

/// The transports a Skipper drives, as a profile and a map name them.
const RUNS: [&str; 2] = ["enip-io", "modbus-tcp"];

/// How a map names a device by its profile: `device:STEM`.
const BY_PROFILE: &str = "device:";

/// The longest point or device name a Skipper takes
/// (`helmsman_nodecore::iomap::NAME_MAX`).
pub const NAME_MAX: usize = 32;

/// The device params a Skipper reads, by transport (`helmsman-nodecore`'s
/// `iomap.rs`): the rest are a box's (`cycle_ms`, `eds=`, ...).
fn param_kept(driver: &str, key: &str) -> bool {
    match driver {
        "enip-io" => matches!(
            key,
            "profile"
                | "connection"
                | "config"
                | "config_data"
                | "o2t"
                | "t2o"
                | "run_idle"
                | "rpi_ms"
                | "multiplier"
                | "timeout_ms"
        ),
        "modbus-tcp" => matches!(key, "unit" | "timeout_ms"),
        _ => false,
    }
}

/// A channel (upper case) to its address on each transport.
type Channels = BTreeMap<String, BTreeMap<String, String>>;

/// One profile, as far as a Skipper needs it. `profile_skim` keeps neither
/// a transport's params nor a channel's per-transport address, which is
/// what a Skipper's line is made of.
#[derive(Debug, Default)]
struct Profile {
    /// `transport DRIVER k=v ...`, in the profile's order.
    transports: Vec<(String, Vec<(String, String)>)>,
    channels: Channels,
}

/// Each channel (upper case) of a profile's text to its address on each
/// transport.
pub(crate) fn profile_addresses(text: &str) -> Channels {
    read_profile(text).channels
}

fn read_profile(text: &str) -> Profile {
    let kv = |rest: &[&str]| -> Vec<(String, String)> {
        rest.iter()
            .filter_map(|t| t.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let mut p = Profile::default();
    for line in text.lines() {
        let w: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        match w.as_slice() {
            ["transport", driver, rest @ ..] => p.transports.push(((*driver).to_string(), kv(rest))),
            ["in" | "out", name, _ty, rest @ ..] => {
                let at = kv(rest)
                    .into_iter()
                    .filter(|(k, _)| RUNS.contains(&k.as_str()) || p.transports.iter().any(|(d, _)| d == k))
                    .collect();
                p.channels.insert(name.to_ascii_uppercase(), at);
            }
            _ => {}
        }
    }
    p
}

/// An endpoint's host and `:PORT` (empty without one); `None` for an
/// identity (`cip=`, `mac=`, `modbus=`).
fn host_port(endpoint: &str) -> Option<(&str, &str)> {
    if endpoint.contains('=') {
        return None;
    }
    Some(
        endpoint
            .rsplit_once(':')
            .filter(|(_, p)| p.parse::<u16>().is_ok())
            .map_or((endpoint, ""), |(h, _)| (h, &endpoint[h.len()..])),
    )
}

/// A device line, with no trailing space.
fn device_line(name: &str, driver: &str, at: &str, params: &[(String, String)]) -> String {
    let mut l = format!("device {name} {driver} {at}");
    for (k, v) in params.iter().filter(|(k, _)| param_kept(driver, k)) {
        l.push(' ');
        l.push_str(k);
        l.push('=');
        l.push_str(v);
    }
    l
}

/// Where a project device's points go: its transport and the profile's
/// channels, under the Skipper's device when it is one of the Skipper's.
struct Via {
    /// The name its lines carry in the map sent: the one spelling a Skipper
    /// accepts (it reads a device reference in the case it was declared).
    line: String,
    /// The Skipper's device it is, or `None` when it is sent itself.
    skippers: Option<String>,
    /// The project's names win on it (it is the Skipper's device by its
    /// address); else its points are left to the Skipper's.
    own: bool,
    driver: String,
    channels: Option<Channels>,
}

/// What [`for_skipper`] made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForSkipper {
    /// The map to send, when nothing was refused.
    pub map: String,
    /// What was left to the Skipper's own list, in words.
    pub notes: Vec<String>,
    /// What cannot go to a Skipper, in words, one a device or point.
    pub refused: Vec<String>,
    /// Among them a device named by an identity no scan has given an
    /// address for: a scan may find it.
    pub unfound: bool,
}

/// What the project's names change in the Skipper's own lines.
#[derive(Default)]
struct Names {
    /// A Skipper device (lower case) to the project's name for it.
    devices: BTreeMap<String, String>,
    /// A Skipper point (its device and name, lower case) to the project's
    /// name for it.
    points: BTreeMap<(String, String), String>,
    /// Skipper points (device, name; lower case) that lose their place to
    /// a project point that takes their name on another channel.
    dropped: BTreeSet<(String, String)>,
}

/// `line` with its `n`th word (from 0) replaced.
fn with_word(line: &str, n: usize, new: &str) -> String {
    let mut out = String::new();
    let mut k = 0;
    let mut in_word = false;
    for c in line.chars() {
        if c.is_whitespace() {
            in_word = false;
            out.push(c);
        } else {
            if !in_word {
                in_word = true;
                k += 1;
                if k == n + 1 {
                    out.push_str(new);
                }
            }
            if k != n + 1 {
                out.push(c);
            }
        }
    }
    out
}

/// A line of the Skipper's own list under the project's names.
fn renamed(line: &str, names: &Names) -> String {
    let code = line.split('#').next().unwrap_or("");
    let one = iomap::skim(code);
    if let Some(d) = one.devices.first() {
        if let Some(new) = names.devices.get(&d.name.to_ascii_lowercase()) {
            return with_word(line, 1, new);
        }
    } else if let Some(s) = one.signals.first() {
        let dev = s.device.to_ascii_lowercase();
        let mut l = line.to_string();
        if let Some(new) = names.points.get(&(dev.clone(), s.name.to_ascii_lowercase())) {
            l = with_word(&l, 1, new);
        }
        if let Some(new) = names.devices.get(&dev) {
            l = with_word(&l, 3, new);
        }
        return l;
    }
    line.to_string()
}

impl ForSkipper {
    /// The words for the Messages: what was refused (the deploy stops),
    /// else what was left to the Skipper.
    #[must_use]
    pub fn words(&self) -> Option<String> {
        if !self.refused.is_empty() {
            return Some(format!(
                "Not deployed: the Skipper cannot run {}",
                self.refused.join("; ")
            ));
        }
        (!self.notes.is_empty()).then(|| self.notes.join(" "))
    }
}

/// The devices of a map: name and host (empty for an identity).
#[must_use]
pub fn devices(map: &str) -> Vec<(String, String)> {
    iomap::skim(map)
        .devices
        .into_iter()
        .map(|d| {
            let host = host_port(&d.endpoint).map_or("", |(h, _)| h).to_string();
            (d.name, host)
        })
        .collect()
}

/// What the map is made of, in the project's order: a line as it goes, or
/// a point still to be placed (its name may be one a rename frees).
enum Slot {
    Text(String),
    Point(usize),
}

/// A project point waiting to be placed.
struct Pending {
    s: MapSignal,
    code: String,
}

/// What [`merge`] made, and what only the deploy can use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Merged {
    pub out: ForSkipper,
    /// The project's points (lower-case name, and its device) on a device that has the
    /// Skipper's device's name at another address: left out, or kept at
    /// the old address by the Skipper's own line. A program that uses one
    /// is refused by the deploy, which sees the program.
    pub moved: Vec<(String, String)>,
}

/// The map a deploy sends a Skipper that runs `node`, for the project's
/// `project` map ([module docs](self)). `profile` gives a profile's text
/// by its stem (`moxa-iologik-e1213`), `found` the address the last scan
/// saw at an identity (`cip=...`).
#[must_use]
pub fn for_skipper(
    project: Option<&str>,
    node: &str,
    profile: &dyn Fn(&str) -> Option<String>,
    found: &dyn Fn(&str) -> Option<String>,
) -> ForSkipper {
    merge(project, node, profile, found).out
}

/// [`for_skipper`], with what the deploy needs besides ([`Merged`]).
///
/// A project point takes the Skipper's point of its name only when it is
/// that point: on the Skipper's device (under the rules above), in its
/// direction and on its resolved channel. Any other point of that name is
/// refused, naming both, unless a rename in this same map frees the name.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn merge(
    project: Option<&str>,
    node: &str,
    profile: &dyn Fn(&str) -> Option<String>,
    found: &dyn Fn(&str) -> Option<String>,
) -> Merged {
    let mut out = ForSkipper::default();
    // The Skipper's own list, less its placeholders: those were another
    // program's (Nick, 2026-11-25: simulated I/O "should also be wiped
    // when a new file is created"); this project's own come with it.
    let mut own = String::new();
    for l in node.lines().filter(|l| {
        l.trim() != crate::placeholders::HEADER
            && iomap::skim(l).signals.first().is_none_or(|s| s.device != "sim")
    }) {
        own.push_str(l);
        own.push('\n');
    }
    let node = own.as_str();
    let theirs = iomap::skim(node);
    let node_lines: BTreeSet<&str> = node.lines().map(str::trim).collect();
    let mut names = Names::default();
    let mut added: Vec<Slot> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();
    // Each project device by lower-case name: where its points go, `None`
    // when it was refused.
    let mut via: BTreeMap<String, Option<Via>> = BTreeMap::new();
    for l in project.unwrap_or("").lines() {
        let code = l.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            if l.trim() == crate::placeholders::HEADER {
                added.push(Slot::Text(l.trim().to_string()));
            }
            continue;
        }
        let one = iomap::skim(code);
        if let Some(d) = one.devices.first() {
            let v = device(
                d,
                node_lines.contains(code),
                &theirs.devices,
                profile,
                found,
                &mut names,
                &mut out,
                &mut added,
            );
            via.insert(d.name.to_ascii_lowercase(), v);
        } else if let Some(s) = one.signals.first() {
            if s.device == "sim" {
                // A placeholder never takes the name of a real point.
                if let Some(t) = theirs
                    .signals
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(&s.name))
                {
                    out.refused.push(format!(
                        "{}: the Skipper already has a point of that name ({} on {}, {}), and a simulated point of the same name would stand in for it. Rename the simulated point, or delete its line to use the real one",
                        s.name, t.dir, t.device, t.point
                    ));
                }
                // One whose name is too long for a Skipper goes quietly: the
                // program's port is what has to change, and the deploy says so.
                if s.name.len() <= NAME_MAX {
                    added.push(Slot::Text(code.to_string()));
                }
            } else {
                added.push(Slot::Point(pending.len()));
                pending.push(Pending {
                    s: s.clone(),
                    code: code.to_string(),
                });
            }
        } else {
            // Not a device or a point: the Skipper says what it is.
            added.push(Slot::Text(code.to_string()));
        }
    }
    let mut moved = Vec::new();
    let placed = place(&pending, &theirs.signals, &via, &mut names, &mut moved, &mut out);
    // The Skipper's own lines, under the project's names for them.
    let mut map = node
        .lines()
        .filter(|l| {
            let one = iomap::skim(l.split('#').next().unwrap_or(""));
            one.signals.first().is_none_or(|p| {
                !names
                    .dropped
                    .contains(&(p.device.to_ascii_lowercase(), p.name.to_ascii_lowercase()))
            })
        })
        .map(|l| renamed(l, &names))
        .collect::<Vec<_>>()
        .join("\n");
    let lines: Vec<&str> = added
        .iter()
        .filter_map(|slot| match slot {
            Slot::Text(t) => Some(t.as_str()),
            Slot::Point(i) => placed.get(*i).and_then(|l| l.as_deref()),
        })
        .collect();
    if !lines.is_empty() {
        if !map.is_empty() {
            map.push('\n');
        }
        map.push_str(&lines.join("\n"));
    }
    map.push('\n');
    out.map = map;
    moved.sort();
    moved.dedup();
    Merged { out, moved }
}

/// A project device line: sent in the Skipper's form, left to the
/// Skipper's own, or refused (`None`).
#[allow(clippy::too_many_arguments)]
fn device(
    d: &MapDevice,
    copied: bool,
    theirs: &[MapDevice],
    profile: &dyn Fn(&str) -> Option<String>,
    found: &dyn Fn(&str) -> Option<String>,
    names: &mut Names,
    out: &mut ForSkipper,
    added: &mut Vec<Slot>,
) -> Option<Via> {
    let name = d.name.as_str();
    let stem = d.driver.strip_prefix(BY_PROFILE);
    let channels = || stem.and_then(profile).map(|t| read_profile(&t).channels);
    let (host, port) = match host_port(&d.endpoint) {
        Some((h, p)) => (Some(h.to_string()), p),
        None => (found(&d.endpoint), ""),
    };
    // One of the Skipper's own: copied in before, the same name, or the
    // same address. At its address the project's name for it wins; the
    // same name at another address is left to the Skipper's line.
    let at_host = |n: &MapDevice| {
        host.as_deref()
            .is_some_and(|h| host_port(&n.endpoint).is_some_and(|(x, _)| x == h))
    };
    let by_name = theirs.iter().find(|n| n.name.eq_ignore_ascii_case(name));
    let one = match by_name {
        Some(n) => Some((n, copied || at_host(n))),
        None => theirs.iter().find(|n| at_host(n)).map(|n| (n, true)),
    };
    if let Some((n, own)) = one {
        let key = n.name.to_ascii_lowercase();
        let taken = names.devices.contains_key(&key) && !n.name.eq_ignore_ascii_case(name);
        let own = own && !taken;
        if own && !n.name.eq_ignore_ascii_case(name) {
            if name.len() > NAME_MAX {
                out.refused.push(format!(
                    "{name}: a Skipper names a device in at most {NAME_MAX} characters, and this is {}. Give it a shorter name",
                    name.len()
                ));
                return None;
            }
            names.devices.insert(key, name.to_string());
        }
        // One spelling: names apart only in case are the same device, and the
        // Skipper reads a reference in the case it was declared.
        let line = if own && !n.name.eq_ignore_ascii_case(name) {
            name.to_string()
        } else {
            n.name.clone()
        };
        return Some(Via {
            line,
            skippers: Some(n.name.clone()),
            own,
            driver: n.driver.clone(),
            channels: channels(),
        });
    }
    let refuse = |out: &mut ForSkipper, why: String| {
        out.refused.push(format!("{name}: {why}"));
        None
    };
    let Some(host) = host else {
        out.unfound = true;
        return refuse(
            out,
            format!(
                "the network scan did not find it at {}. Check it is powered and on the Skipper's network",
                d.endpoint
            ),
        );
    };
    let at = format!("{host}{port}");
    if RUNS.contains(&d.driver.as_str()) {
        added.push(Slot::Text(device_line(name, &d.driver, &at, &d.params)));
        return Some(Via {
            line: name.to_string(),
            skippers: None,
            own: false,
            driver: d.driver.clone(),
            channels: None,
        });
    }
    let Some(stem) = stem else {
        return refuse(
            out,
            format!(
                "its driver {} is not one (a Skipper drives Modbus TCP and EtherNet/IP devices)",
                d.driver
            ),
        );
    };
    let Some(text) = profile(stem) else {
        return refuse(
            out,
            format!("the project has no {stem}.device to read its channels from"),
        );
    };
    let p = read_profile(&text);
    let Some((t, tparams)) = p.transports.iter().find(|(d, _)| RUNS.contains(&d.as_str())) else {
        return refuse(out, format!("{stem} has no Modbus TCP or EtherNet/IP transport"));
    };
    // The line's own `TRANSPORT.KEY=VALUE` over the profile's.
    let mut ps = tparams.clone();
    for (k, v) in &d.params {
        if let Some(k) = k.strip_prefix(&format!("{t}.")) {
            ps.retain(|(x, _)| x != k);
            ps.push((k.to_string(), v.clone()));
        }
    }
    added.push(Slot::Text(device_line(name, t, &at, &ps)));
    Some(Via {
        line: name.to_string(),
        skippers: None,
        own: false,
        driver: t.clone(),
        channels: Some(p.channels),
    })
}

/// Whether `point` is an address of a transport's own kind (a Modbus
/// address on a Modbus unit, a channel or an assembly offset on an
/// EtherNet/IP one).
fn address_fits(driver: &str, point: &str) -> bool {
    let head = point.split(':').next().unwrap_or("");
    match driver {
        "modbus-tcp" => matches!(head, "di" | "coil" | "ir" | "hr"),
        "enip-io" => matches!(head, "di" | "do" | "in" | "out"),
        _ => true,
    }
}

/// The place a point's address names on its device, spelling aside:
/// `do:3` and `out:0.3` are one bit of an EtherNet/IP unit's output
/// assembly, which the Skipper reads as one channel (it refuses a second
/// name for it).
fn place_of(driver: &str, point: &str) -> String {
    let num = |t: &str| t.parse::<u32>().ok();
    let head = point.split(':').next().unwrap_or("");
    let rest = point.get(head.len() + 1..).unwrap_or("");
    let bits = |from: u32, to: u32| format!("{from}..{to}");
    let found = match driver {
        "enip-io" => match head {
            "di" | "do" => num(rest).map(|n| bits(n, n + 1)),
            "in" | "out" => match rest.split_once('.') {
                Some((b, i)) => num(b).zip(num(i)).map(|(b, i)| bits(b * 8 + i, b * 8 + i + 1)),
                None => rest.split_once(':').and_then(|(off, f)| {
                    let width = match f {
                        "u8" | "i8" => 1,
                        "u16" | "i16" => 2,
                        "u32" | "i32" | "f32" => 4,
                        _ => return None,
                    };
                    num(off).map(|o| bits(o * 8, (o + width) * 8))
                }),
            },
            _ => None,
        },
        "modbus-tcp" => {
            let (addr, fmt) = rest.split_once(':').map_or((rest, ""), |(a, f)| (a, f));
            num(addr).map(|a| format!("{head}:{a}:{fmt}"))
        }
        _ => None,
    };
    found.unwrap_or_else(|| point.to_string())
}

/// A project point's address on its device's transport: the point as
/// written when it is an address the transport has, the profile's address
/// for its channel (`ch:NAME`), `None` when it is neither.
fn address_of(v: &Via, s: &MapSignal) -> Option<String> {
    match (&v.channels, s.point.strip_prefix("ch:")) {
        (Some(ch), Some(c)) => ch
            .get(&c.to_ascii_uppercase())
            .and_then(|a| a.get(&v.driver))
            .cloned(),
        (_, None) => address_fits(&v.driver, &s.point).then(|| s.point.clone()),
        (None, Some(_)) => None,
    }
}

/// Places the project's points: the lines each goes as (`None`: it goes
/// as the Skipper's own line under its name, or not at all).
///
/// First every point on the channel of a point of the Skipper's own device
/// names that point; then every other point must have a name no point has
/// by then, so a name a rename frees can be taken, and two names can swap.
#[allow(clippy::too_many_lines)]
fn place(
    pending: &[Pending],
    theirs: &[MapSignal],
    via: &BTreeMap<String, Option<Via>>,
    names: &mut Names,
    moved: &mut Vec<(String, String)>,
    out: &mut ForSkipper,
) -> Vec<Option<String>> {
    let via_of = |p: &Pending| via.get(&p.s.device.to_ascii_lowercase());
    // The Skipper's point (by index) each project point is.
    let mut is: Vec<Option<usize>> = vec![None; pending.len()];
    for (i, p) in pending.iter().enumerate() {
        let Some(Some(v)) = via_of(p) else { continue };
        let (Some(n), true) = (&v.skippers, v.own) else {
            continue;
        };
        let Some(at) = address_of(v, &p.s) else { continue };
        let here = place_of(&v.driver, &at);
        let Some(k) = theirs.iter().position(|t| {
            t.dir == p.s.dir && t.device.eq_ignore_ascii_case(n) && place_of(&v.driver, &t.point) == here
        }) else {
            continue;
        };
        let key = (n.to_ascii_lowercase(), theirs[k].name.to_ascii_lowercase());
        if let Some(first) = names.points.get(&key) {
            out.refused.push(format!(
                "{} and {first} are on one channel of {}. Give each point its own channel",
                p.s.name, p.s.device
            ));
        } else {
            names.points.insert(key, p.s.name.clone());
            is[i] = Some(k);
        }
    }
    // Every name in the map once the renames are made: the Skipper's
    // points under their final names, then the project's own as placed.
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    for (k, t) in theirs.iter().enumerate() {
        let key = (t.device.to_ascii_lowercase(), t.name.to_ascii_lowercase());
        let fin = names.points.get(&key).unwrap_or(&t.name).to_ascii_lowercase();
        if let Some(&first) = taken.get(&fin) {
            let me = is.iter().position(|m| *m == Some(k));
            let (renamed_one, other) = match me {
                Some(i) => (&pending[i], &theirs[first]),
                None => match is.iter().position(|m| *m == Some(first)) {
                    Some(i) => (&pending[i], t),
                    None => continue,
                },
            };
            // The one the project did not name goes, so the map never binds
            // the name to a channel the project did not give it.
            names.dropped.insert((
                other.device.to_ascii_lowercase(),
                other.name.to_ascii_lowercase(),
            ));
            out.refused.push(taken_words(&renamed_one.s, other));
        } else {
            taken.insert(fin, k);
        }
    }
    let mut lines: Vec<Option<String>> = vec![None; pending.len()];
    let mut placed: BTreeSet<String> = BTreeSet::new();
    for (i, p) in pending.iter().enumerate() {
        if is[i].is_some() {
            placed.insert(p.s.name.to_ascii_lowercase());
        }
    }
    for (i, p) in pending.iter().enumerate() {
        if is[i].is_some() {
            continue;
        }
        let s = &p.s;
        let name = s.name.as_str();
        let lower = name.to_ascii_lowercase();
        let dev = via_of(p);
        // On a refused device: nothing to send it on, and said there.
        if matches!(dev, Some(None)) {
            continue;
        }
        let v = dev.and_then(|v| v.as_ref());
        // A device with the Skipper's device's name at another address: its
        // points are the Skipper's, at the Skipper's address.
        if let Some(Via {
            skippers: Some(n),
            own: false,
            ..
        }) = v
        {
            moved.push((lower.clone(), s.device.clone()));
            if !taken.contains_key(&lower) {
                out.notes.push(format!(
                    "{name} is left out: its device is the Skipper's {n}, whose points are its own."
                ));
            }
            continue;
        }
        // A name the map already has, on another point.
        if let Some(&k) = taken.get(&lower) {
            let mut why = taken_words(s, &theirs[k]);
            if let Some(v) = v
                && v.skippers.is_some()
                && address_of(v, s).is_none()
                && v.channels.is_some()
            {
                // The channel did not resolve either: say so in the same line.
                why.push_str(&format!(" ({} is not a channel of {})", s.point, v.driver));
            }
            out.refused.push(why);
            continue;
        }
        if placed.contains(&lower) {
            continue;
        }
        if name.len() > NAME_MAX && v.is_none_or(|v| v.skippers.is_none() || v.own) {
            out.refused.push(format!(
                "{name}: a Skipper names a point in at most {NAME_MAX} characters, and this is {}. Give it a shorter name",
                name.len()
            ));
            continue;
        }
        let Some(v) = v else {
            // A device the project does not declare (the Skipper says which).
            lines[i] = Some(p.code.clone());
            placed.insert(lower);
            continue;
        };
        let Some(at) = address_of(v, s) else {
            let c = s.point.strip_prefix("ch:").unwrap_or(&s.point);
            out.refused
                .push(format!("{name}: {} has no channel {c} on {}", s.device, v.driver));
            continue;
        };
        let dir = if s.dir == "in" { "in " } else { "out" };
        let mut line = format!("{dir} {name} {} {} {at}", s.ty, v.line);
        for t in &s.tail {
            line.push(' ');
            line.push_str(t);
        }
        lines[i] = Some(line);
        placed.insert(lower);
    }
    lines
}

/// A project point whose name the Skipper has on another point: both said.
fn taken_words(s: &MapSignal, t: &MapSignal) -> String {
    format!(
        "{}: io.map has it on {} of {}, and the Skipper has {} on {} of {}. Give one of them another name",
        s.name, s.point, s.device, t.name, t.point, t.device
    )
}
