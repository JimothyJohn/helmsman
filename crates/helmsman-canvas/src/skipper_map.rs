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
//!   and its program may use their points. A project device that is one
//!   of them (the same transport, address, port and unit or connection)
//!   is that device, under the project's name; a project point on the
//!   same channel of it replaces the Skipper's point's name, and the
//!   Skipper's other points follow the project's device. One at the same
//!   address that differs in any of them is refused; one under a Skipper
//!   device's name elsewhere is not that device, and stops a program that
//!   uses its points. A point under the name of another of the Skipper's
//!   points, a placeholder under a real point's name and a name given
//!   twice are refused too.
//! - **The project's `io.map` on top**, each device the Skipper can run:
//!   a `device:STEM` line becomes the first of the profile's transports a
//!   Skipper drives, at the address its endpoint names (a host, or an
//!   identity the last scan found), with that transport's params; each
//!   `ch:NAME` point becomes that transport's address for the channel.
//!   `sim` points are kept. A point on a channel the Skipper's list
//!   already has a point on is that point, under the project's name.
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

/// The addresses and connection a device is run on: two devices are one
/// device only when every part is known and the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ident {
    transport: String,
    host: Option<[u8; 4]>,
    port: Option<u16>,
    /// The Modbus unit, or the EtherNet/IP connection, as one string.
    link: Option<String>,
    /// All of it, in words.
    shown: String,
}

impl Ident {
    /// The same device: nothing unknown, nothing different.
    fn same(&self, o: &Self) -> bool {
        self.transport == o.transport
            && self.host.is_some()
            && self.host == o.host
            && self.port.is_some()
            && self.port == o.port
            && self.link.is_some()
            && self.link == o.link
    }

    /// At the same address (a host both know).
    fn at(&self, o: &Self) -> bool {
        self.host.is_some() && self.host == o.host
    }

    /// What differs from `o`, for the words.
    fn differs(&self, o: &Self) -> String {
        let mut d = Vec::new();
        if self.transport == o.transport {
            if self.host != o.host || self.host.is_none() {
                d.push("address");
            }
            if self.port.is_none() || self.port != o.port {
                d.push("port");
            }
            if self.link.is_none() || self.link != o.link {
                d.push(if self.transport == "modbus-tcp" {
                    "unit"
                } else {
                    "connection"
                });
            }
        } else {
            d.push("transport");
        }
        d.join(" and ")
    }
}

fn ipv4(h: &str) -> Option<[u8; 4]> {
    let mut parts = h.split('.');
    let mut out = [0u8; 4];
    for o in &mut out {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *o = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// A number written in digits only, without its leading zeros.
fn digits(v: &str) -> String {
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
        v.parse::<u64>().map_or_else(|_| v.to_string(), |n| n.to_string())
    } else {
        v.to_string()
    }
}

/// A device's identity, from its endpoint (`port` with its colon) and
/// the params of its line. A connection's pace (`rpi_ms`, `multiplier`,
/// `timeout_ms`) is not part of it.
fn identity(driver: &str, host: &str, port: &str, params: &[(String, String)]) -> Ident {
    let modbus = driver == "modbus-tcp";
    let port_text = port.trim_start_matches(':');
    let port_n = if port_text.is_empty() {
        Some(if modbus { 502 } else { 44818 })
    } else if port_text.bytes().all(|b| b.is_ascii_digit()) {
        port_text.parse::<u16>().ok()
    } else {
        None
    };
    let get = |k: &str| -> Vec<&str> {
        params
            .iter()
            .filter(|(x, _)| x == k)
            .map(|(_, v)| v.as_str())
            .collect()
    };
    let (link, link_shown) = if modbus {
        let units = get("unit");
        let shown = if units.is_empty() {
            "1".to_string()
        } else {
            units.join(" and ")
        };
        let n = match units.as_slice() {
            [] => Some(1u8),
            [u] if u.bytes().all(|b| b.is_ascii_digit()) => u.parse::<u8>().ok().filter(|n| *n != 0),
            _ => None,
        };
        (n.map(|n| n.to_string()), format!("unit {shown}"))
    } else {
        let mut known = true;
        let conn = get("connection");
        known &= conn.len() < 2;
        let mut shown = format!(
            "connection {}",
            conn.first().copied().unwrap_or("exclusive-owner")
        );
        for k in ["profile", "config", "o2t", "t2o", "config_data", "run_idle"] {
            match get(k).as_slice() {
                [] => {}
                [v] => {
                    shown = format!("{shown} {k}={}", digits(v));
                }
                _ => known = false,
            }
        }
        (known.then(|| shown.clone()), shown)
    };
    let label = match driver {
        "modbus-tcp" => "Modbus TCP (modbus-tcp)",
        "enip-io" => "EtherNet/IP (enip-io)",
        other => other,
    };
    let shown = format!(
        "{label} {host} port {} {link_shown}",
        port_n.map_or_else(|| port_text.to_string(), |p| p.to_string())
    );
    Ident {
        transport: driver.to_string(),
        host: ipv4(host),
        port: port_n,
        link,
        shown,
    }
}

/// A device as the Skipper would run it: its driver, the params of its
/// line, and the profile's channels.
type Resolved = (String, Vec<(String, String)>, Option<Channels>);

/// Where a project device's points go.
enum Via {
    /// One of the Skipper's, by its whole identity: sent under the
    /// project's name, its points on the Skipper's channels under the
    /// project's names. Its name on the Skipper, its driver, and the
    /// profile's channels.
    Exact {
        name: String,
        driver: String,
        channels: Option<Channels>,
        /// `di:` and `do:` counts of a hand-written `profile=` line.
        counts: Option<(u16, u16)>,
    },
    /// Named like one of the Skipper's but not it: nothing of it is sent,
    /// and a point of it that the program uses is refused with `why`.
    Foreign { why: String },
    /// Sent as its own device: its line, its name as declared (the one
    /// spelling a Skipper accepts in a point's line), and where its points
    /// go.
    New {
        driver: String,
        channels: Option<Channels>,
        /// `di:` and `do:` counts of a hand-written `profile=` line.
        counts: Option<(u16, u16)>,
        line: String,
        name: String,
    },
    /// Refused (said already).
    Refused,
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
    /// A project point left out of `map` for a reason that stops a deploy
    /// whose program uses it: its lower-case name and the words. Not used
    /// by the program, it is only said (a note) and its line stays in the
    /// project.
    pub held: Vec<(String, String)>,
    /// The Skipper's points the project names otherwise: the Skipper's
    /// name, the project's, and where the point is (device and channel,
    /// as the list sent has them). A program port under the Skipper's
    /// name has no point in `map` any more.
    pub renamed: Vec<(String, String, String)>,
}

/// What the project's names change in the Skipper's own lines.
#[derive(Default)]
struct Names {
    /// A Skipper device (lower case) to the project's name for it.
    devices: BTreeMap<String, String>,
    /// A Skipper point (its device and name, lower case) to the project's
    /// name for it.
    points: BTreeMap<(String, String), String>,
    /// A Skipper point (its device and name, lower case) to the options
    /// of the project's line for it (`unit=`, `min=`, ...), which go in
    /// place of the Skipper's.
    opts: BTreeMap<(String, String), Vec<String>>,
    /// Skipper points (device, name; lower case) a project point of the
    /// same name is not: out of the map, so it never binds the name to a
    /// channel the project did not give it (the merge is refused anyway).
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

/// A Skipper point line (`tail`: its words after the address) with the
/// project's options `opts` in place of its own shown ones: what the
/// Skipper keeps for itself (`poll_ms=`, `safe=`, ...) stays unless the
/// project says it too. Unchanged, word for word, when they agree.
fn with_options(line: &str, tail: &[String], opts: &[String]) -> String {
    let key = |t: &str| t.split_once('=').map_or(t, |(k, _)| k).to_string();
    let mine: Vec<String> = opts.iter().map(|t| key(t)).collect();
    let mut next: Vec<String> = tail
        .iter()
        .filter(|t| {
            let k = key(t);
            !SHOWN.contains(&k.as_str()) && !mine.contains(&k)
        })
        .cloned()
        .collect();
    next.extend(opts.iter().cloned());
    let mut was = tail.to_vec();
    let mut now = next.clone();
    was.sort();
    now.sort();
    if was == now {
        return line.to_string();
    }
    let (code, comment) = line.split_once('#').map_or((line, None), |(c, r)| (c, Some(r)));
    let head: Vec<&str> = code.split_whitespace().take(5).collect();
    let mut out = head.join(" ");
    for t in &next {
        out.push(' ');
        out.push_str(t);
    }
    if let Some(r) = comment {
        out.push_str(" #");
        out.push_str(r);
    }
    out
}

/// A line of the Skipper's own list under the project's names (a name the
/// same but for case stays the Skipper's spelling).
fn renamed(line: &str, names: &Names) -> String {
    let code = line.split('#').next().unwrap_or("");
    let one = iomap::skim(code);
    let new_of = |old: &str, new: Option<&String>| new.filter(|n| !n.eq_ignore_ascii_case(old)).cloned();
    if let Some(d) = one.devices.first() {
        if let Some(new) = new_of(&d.name, names.devices.get(&d.name.to_ascii_lowercase())) {
            return with_word(line, 1, &new);
        }
    } else if let Some(s) = one.signals.first() {
        let dev = s.device.to_ascii_lowercase();
        let mut l = line.to_string();
        if let Some(new) = new_of(
            &s.name,
            names.points.get(&(dev.clone(), s.name.to_ascii_lowercase())),
        ) {
            l = with_word(&l, 1, &new);
        }
        if let Some(new) = new_of(&s.device, names.devices.get(&dev)) {
            l = with_word(&l, 3, &new);
        }
        if let Some(opts) = names.opts.get(&(dev, s.name.to_ascii_lowercase())) {
            l = with_options(&l, &s.tail, opts);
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

/// The options of a point line that are the project's to say: what the
/// point is shown as (helmsman-nodecore `iomap.rs`), and its wiring.
const SHOWN: [&str; 7] = ["unit", "min", "max", "warn", "alarm", "decimals", "wired"];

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

/// What a merge reads while it goes.
struct Ctx<'a> {
    theirs: &'a iomap::MapText,
    idents: Vec<Ident>,
    node_lines: BTreeSet<&'a str>,
    profile: &'a dyn Fn(&str) -> Option<String>,
    found: &'a dyn Fn(&str) -> Option<String>,
}

/// The map a deploy sends a Skipper that runs `node`, for the project's
/// `project` map ([module docs](self)). `profile` gives a profile's text
/// by its stem (`moxa-iologik-e1213`), `found` the address the last scan
/// saw at an identity (`cip=...`).
///
/// A project point takes the Skipper's point of its name only when it is
/// that point: on the Skipper's device, in its direction and on its
/// channel. Any other point of that name is refused, naming both, even
/// when the project renames the Skipper's point of that name.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn for_skipper(
    project: Option<&str>,
    node: &str,
    profile: &dyn Fn(&str) -> Option<String>,
    found: &dyn Fn(&str) -> Option<String>,
) -> ForSkipper {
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
    let c = Ctx {
        idents: theirs
            .devices
            .iter()
            .map(|n| {
                let (h, p) = host_port(&n.endpoint).unwrap_or((n.endpoint.as_str(), ""));
                identity(&n.driver, h, p, &n.params)
            })
            .collect(),
        node_lines: node.lines().map(str::trim).collect(),
        theirs: &theirs,
        profile,
        found,
    };
    let mut names = Names::default();
    let mut added: Vec<String> = Vec::new();
    let project = project.unwrap_or("");
    // First every device of the project, wherever its line is: a point
    // belongs to the device of its name, above that line or below it.
    let mut via: BTreeMap<String, Via> = BTreeMap::new();
    for l in project.lines() {
        let code = l.split('#').next().unwrap_or("").trim();
        let one = iomap::skim(code);
        if let Some(d) = one.devices.first() {
            let key = d.name.to_ascii_lowercase();
            if via.contains_key(&key) {
                out.refused.push(format!(
                    "{}: the project has two devices of this name; each needs its own",
                    d.name
                ));
                continue;
            }
            let v = device(&c, d, code, &mut names, &mut out);
            via.insert(key, v);
        } else if let ["device", name, ..] = code.split_whitespace().collect::<Vec<_>>().as_slice()
            && let Some(n) = theirs.devices.iter().find(|n| n.name.eq_ignore_ascii_case(name))
        {
            // Under a Skipper device's name, with no address to compare.
            via.insert(
                name.to_ascii_lowercase(),
                Via::Foreign {
                    why: format!(
                        "its device {name} has no address in the project, so it is not the Skipper's {} ({}). Do not use the Skipper's points for it: give it an address, or another name",
                        n.name,
                        c.idents[theirs.devices.iter().position(|x| x.name == n.name).unwrap_or(0)].shown
                    ),
                },
            );
        }
    }
    one_name_each(&c, &names, &mut via, &mut out);
    // Then each line in its order.
    let mut placed: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for l in project.lines() {
        let code = l.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            if l.trim() == crate::placeholders::HEADER {
                added.push(l.trim().to_string());
            }
            continue;
        }
        let one = iomap::skim(code);
        if let Some(d) = one.devices.first() {
            if let Some(Via::New { line, .. }) = via.get(&d.name.to_ascii_lowercase())
                && placed.insert(d.name.to_ascii_lowercase())
            {
                added.push(line.clone());
            }
        } else if let Some(s) = one.signals.into_iter().next().or_else(|| loud_sim(code)) {
            if let Some(first) = seen.insert(s.name.to_ascii_lowercase(), s.name.clone()) {
                out.refused.push(format!(
                    "{}: the project gives this name to two points ({first} and {}); each point needs its own name",
                    s.name, s.name
                ));
                // Said as well, whatever else is wrong with this one.
                point(&c, &s, code, &via, &mut names, &mut out, &mut Vec::new());
                continue;
            }
            point(&c, &s, code, &via, &mut names, &mut out, &mut added);
        } else if code.split_whitespace().next() == Some("device")
            && code
                .split_whitespace()
                .nth(1)
                .is_some_and(|n| matches!(via.get(&n.to_ascii_lowercase()), Some(Via::Foreign { .. })))
        {
            // Not sent: it has no address, and its name is the Skipper's.
        } else {
            // Not a device or a point: the Skipper says what it is.
            added.push(code.to_string());
        }
    }
    // The Skipper's own lines, under the project's names for them.
    let mut map = node
        .lines()
        .filter(|l| {
            iomap::skim(l.split('#').next().unwrap_or(""))
                .signals
                .first()
                .is_none_or(|p| {
                    !names
                        .dropped
                        .contains(&(p.device.to_ascii_lowercase(), p.name.to_ascii_lowercase()))
                })
        })
        .map(|l| renamed(l, &names))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string();
    if !added.is_empty() {
        if !map.is_empty() {
            map.push('\n');
        }
        map.push_str(&added.join("\n"));
    }
    map.push('\n');
    out.map = map;
    for ((dev, old), new) in &names.points {
        if new.eq_ignore_ascii_case(old) {
            continue;
        }
        let Some(p) = c
            .theirs
            .signals
            .iter()
            .find(|p| p.device.eq_ignore_ascii_case(dev) && p.name.eq_ignore_ascii_case(old))
        else {
            continue;
        };
        let device = names.devices.get(dev).unwrap_or(&p.device);
        out.renamed
            .push((p.name.clone(), new.clone(), format!("{device} {}", p.point)));
    }
    out
}

/// Refuses a Skipper device sent under the project's name when another of
/// the Skipper's devices keeps that name in the list sent (two devices of
/// one name): both named as written. Names the project swaps are no clash.
fn one_name_each(c: &Ctx, names: &Names, via: &mut BTreeMap<String, Via>, out: &mut ForSkipper) {
    let sent = |k: usize| {
        let n = &c.theirs.devices[k].name;
        names
            .devices
            .get(&n.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| n.clone())
    };
    for (i, n) in c.theirs.devices.iter().enumerate() {
        let Some(mine) = names.devices.get(&n.name.to_ascii_lowercase()) else {
            continue;
        };
        if mine.eq_ignore_ascii_case(&n.name) {
            continue;
        }
        let Some(j) = (0..c.theirs.devices.len()).find(|&j| j != i && sent(j).eq_ignore_ascii_case(mine))
        else {
            continue;
        };
        out.refused.push(format!(
            "{mine}: the project's {mine} is the Skipper's {} ({}) under another name, and the Skipper has a different device called {} ({}). Give the project's device another name",
            n.name, c.idents[i].shown, c.theirs.devices[j].name, c.idents[j].shown
        ));
        via.insert(mine.to_ascii_lowercase(), Via::Refused);
    }
}

/// A placeholder written `SIM` (the Skipper reads the word in any case),
/// which the skim does not.
fn loud_sim(code: &str) -> Option<MapSignal> {
    let w: Vec<&str> = code.split_whitespace().collect();
    if let [dir @ ("in" | "out"), name, ty, sim, rest @ ..] = w.as_slice()
        && sim.eq_ignore_ascii_case("sim")
    {
        return Some(MapSignal {
            dir: (*dir).to_string(),
            name: (*name).to_string(),
            ty: (*ty).to_string(),
            device: "sim".to_string(),
            point: String::new(),
            unit: None,
            tail: rest.iter().map(|t| (*t).to_string()).collect(),
        });
    }
    None
}

/// A point's address as the transport reads it: numbers without leading
/// zeros, a Modbus register with no format is `u16`, and an EtherNet/IP
/// bit `in:B.b` is the `di:` it counts to.
fn canon(driver: &str, at: &str) -> String {
    let num = |t: &str| {
        if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
            let n = t.trim_start_matches('0');
            if n.is_empty() { "0" } else { n }.to_string()
        } else {
            t.to_string()
        }
    };
    let parts: Vec<String> = at.split(':').map(num).collect();
    match (driver, parts.as_slice()) {
        ("modbus-tcp", [t, n]) if t == "hr" || t == "ir" => format!("{t}:{n}:u16"),
        ("enip-io", [t, a]) if t == "in" || t == "out" => {
            let bit = a.split_once('.').and_then(|(b, bit)| {
                let (b, bit) = (num(b).parse::<usize>().ok()?, num(bit).parse::<usize>().ok()?);
                (bit < 8).then_some(b * 8 + bit)
            });
            bit.map_or_else(
                || parts.join(":"),
                |n| format!("{}:{n}", if t == "in" { "di" } else { "do" }),
            )
        }
        _ => parts.join(":"),
    }
}

/// A project device line: sent in the Skipper's form, one of the
/// Skipper's own, named like one of them, or refused.
fn device(c: &Ctx, d: &MapDevice, code: &str, names: &mut Names, out: &mut ForSkipper) -> Via {
    let name = d.name.as_str();
    let stem = d.driver.strip_prefix(BY_PROFILE);
    let (host, port) = match host_port(&d.endpoint) {
        Some((h, p)) => (Some(h.to_string()), p),
        None => ((c.found)(&d.endpoint), ""),
    };
    // An identity no scan has answered for: the page scans, and asks again.
    let Some(host) = host else {
        out.unfound = true;
        out.refused.push(format!(
            "{name}: the network scan did not find it at {}. Check it is powered and on the Skipper's network",
            d.endpoint
        ));
        return Via::Refused;
    };
    let by_name = c
        .theirs
        .devices
        .iter()
        .position(|n| n.name.eq_ignore_ascii_case(name));
    let resolved: Result<Resolved, (String, bool)> = if RUNS.contains(&d.driver.as_str()) {
        Ok((d.driver.clone(), d.params.clone(), None))
    } else if let Some(stem) = stem {
        match profile_of(c, stem) {
            Err(why) => Err((why, true)),
            Ok(p) => match p.transports.iter().find(|(t, _)| RUNS.contains(&t.as_str())) {
                None => Err((
                    format!("{stem} has no Modbus TCP or EtherNet/IP transport"),
                    false,
                )),
                Some((t, tparams)) => {
                    // The line's own `TRANSPORT.KEY=VALUE` over the profile's.
                    let mut ps = tparams.clone();
                    for (k, v) in &d.params {
                        if let Some(k) = k.strip_prefix(&format!("{t}.")) {
                            ps.retain(|(x, _)| x != k);
                            ps.push((k.to_string(), v.clone()));
                        }
                    }
                    Ok((t.clone(), ps, Some(p.channels)))
                }
            },
        }
    } else {
        Err((
            format!(
                "its driver {} is not one (a Skipper drives Modbus TCP and EtherNet/IP devices)",
                d.driver
            ),
            false,
        ))
    };
    let (driver, ps, channels, id) = match resolved {
        Ok((driver, ps, channels)) => {
            let id = identity(&driver, &host, port, &ps);
            (driver, ps, channels, id)
        }
        Err((why, unread)) => {
            let unread = stem.filter(|_| unread);
            let shown = format!("{} at {host}", d.driver);
            let mine = Ident {
                transport: String::new(),
                host: ipv4(&host),
                port: None,
                link: None,
                shown: shown.clone(),
            };
            if let Some(i) = c.idents.iter().position(|i| i.at(&mine)) {
                out.refused.push(not_the_same(
                    name,
                    &shown,
                    &c.theirs.devices[i].name,
                    &c.idents[i].shown,
                    &unread.map_or_else(
                        || "they differ in transport".to_string(),
                        |stem| format!("the profile {stem} could not be read, so the two cannot be compared"),
                    ),
                ));
                return Via::Refused;
            }
            if let Some(i) = by_name {
                return Via::Foreign {
                    why: foreign(name, &shown, &c.theirs.devices[i].name, &c.idents[i].shown),
                };
            }
            out.refused.push(format!("{name}: {why}"));
            return Via::Refused;
        }
    };
    // A hand-written `profile=` names the unit's channels: a point on one
    // it lacks is refused like a library device's, and a profile nothing
    // knows is refused here (the Skipper would refuse the line).
    let counts = match profile_counts(&driver, &ps) {
        Ok(c) => c,
        Err(why) => {
            out.refused.push(format!("{name}: {why}"));
            return Via::Refused;
        }
    };
    // One of the Skipper's: a line copied from its list, or the same
    // transport, address, port and unit or connection. It is sent under
    // the project's name (the project's names win).
    let exact = c
        .theirs
        .devices
        .iter()
        .position(|n| n.name.eq_ignore_ascii_case(name) && c.node_lines.contains(code))
        .or_else(|| c.idents.iter().position(|i| i.same(&id)));
    if let Some(i) = exact {
        let n = &c.theirs.devices[i];
        let key = n.name.to_ascii_lowercase();
        if let Some(first) = names.devices.get(&key) {
            out.refused.push(format!(
                "{name}: the project's {first} and {name} are both the Skipper's {} ({}). Give the device one name in the project",
                n.name, c.idents[i].shown
            ));
            return Via::Refused;
        }
        if !n.name.eq_ignore_ascii_case(name) {
            // Whether the project's name for it is another of the
            // Skipper's devices is judged once every rename is known
            // ([`one_name_each`]): two names swapped are no clash.
            if name.len() > NAME_MAX {
                out.refused.push(format!(
                    "{name}: a Skipper names a device in at most {NAME_MAX} characters, and this is {}. Give it a shorter name",
                    name.len()
                ));
                return Via::Refused;
            }
        }
        names.devices.insert(key, name.to_string());
        return Via::Exact {
            name: n.name.clone(),
            driver: n.driver.clone(),
            channels,
            counts,
        };
    }
    // At a Skipper device's address, and not it.
    if let Some(i) = c.idents.iter().position(|i| i.at(&id)) {
        out.refused.push(not_the_same(
            name,
            &id.shown,
            &c.theirs.devices[i].name,
            &c.idents[i].shown,
            &id.differs(&c.idents[i]),
        ));
        return Via::Refused;
    }
    // Under a Skipper device's name, somewhere else.
    if let Some(i) = by_name {
        return Via::Foreign {
            why: foreign(name, &id.shown, &c.theirs.devices[i].name, &c.idents[i].shown),
        };
    }
    Via::New {
        line: device_line(name, &driver, &format!("{host}{port}"), &ps),
        driver,
        channels,
        counts,
        name: name.to_string(),
    }
}

/// The `di:` and `do:` counts a hand-written `profile=` line promises
/// (the E1213's, the one profile a Skipper and a box have built in), `None`
/// for a line with no profile, or why the profile is not one.
fn profile_counts(driver: &str, params: &[(String, String)]) -> Result<Option<(u16, u16)>, String> {
    let Some((_, p)) = params.iter().find(|(k, _)| k == "profile") else {
        return Ok(None);
    };
    if driver != "enip-io" {
        return Ok(None);
    }
    if p == "moxa-e1213" {
        Ok(Some((12, 8)))
    } else if p.is_empty() {
        Err(
            "its profile= is empty (the one built in is moxa-e1213). Nothing was sent. Fix the device line"
                .into(),
        )
    } else {
        Err(format!(
            "no profile called {p} (the one built in is moxa-e1213). Nothing was sent. Fix the profile= on the device line"
        ))
    }
}

/// Why a point is on a channel its device's hand-written profile does not
/// have (`do:99` on an E1213 has `do:0` to `do:7`).
fn beyond_profile(s: &MapSignal, counts: Option<(u16, u16)>) -> Option<String> {
    let (di, do_) = counts?;
    let (head, limit) = if s.dir == "in" { ("di", di) } else { ("do", do_) };
    let point = s.point.to_ascii_lowercase();
    let digits = point.strip_prefix(head)?.strip_prefix(':')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A number too big to read is past every channel too (`do:99999`).
    let beyond = digits.parse::<u64>().map_or(true, |n| n >= u64::from(limit));
    beyond.then(|| {
        format!(
            "{} has no channel {} (its profile has {head}:0 to {head}:{})",
            s.device,
            s.point,
            limit.saturating_sub(1)
        )
    })
}

/// A profile's text, read, or why it cannot be.
fn profile_of(c: &Ctx, stem: &str) -> Result<Profile, String> {
    (c.profile)(stem)
        .map(|t| read_profile(&t))
        .ok_or_else(|| format!("the project has no {stem}.device to read its channels from"))
}

/// A project device at a Skipper device's address that is not that device;
/// `reason` says why it cannot be told to be.
fn not_the_same(name: &str, mine: &str, theirs: &str, shown: &str, reason: &str) -> String {
    format!(
        "{name} ({mine}): the Skipper already has {theirs} at that address ({shown}), and {reason}. They are two devices: do not use the points of one for the other. Make them the same device, or give one its own address"
    )
}

/// A project device under a Skipper device's name, not that device.
fn foreign(name: &str, mine: &str, theirs: &str, shown: &str) -> String {
    format!(
        "its device {name} ({mine}) is not the Skipper's {theirs} ({shown}), although the name is the same. Do not use the Skipper's {theirs} points for it: give the device another name, or the Skipper's address"
    )
}

/// A channel as the user wrote it, with the address it comes to.
fn channel(s: &MapSignal, at: Option<&str>) -> String {
    let raw = s.point.strip_prefix("ch:").unwrap_or(&s.point);
    match at {
        Some(a) if a != raw => format!("{raw}, {a}"),
        _ => raw.to_string(),
    }
}

/// A point's direction in words.
fn direction(dir: &str) -> &'static str {
    if dir == "in" { "input" } else { "output" }
}

/// A project point under the name of another of the Skipper's points.
fn clash(s: &MapSignal, at: Option<&str>, q: &MapSignal) -> String {
    format!(
        "{name}: the project's {name} is an {} on {} ({}), and the Skipper's {name} is an {} on {} ({}). They are different points: do not use the Skipper's {name} for the project's, and give one of them another name",
        direction(&s.dir),
        s.device,
        channel(s, at),
        direction(&q.dir),
        q.device,
        q.point,
        name = s.name
    )
}

/// A project point line: sent (its channel as the transport's address),
/// the Skipper's own point under the project's name, left out, or refused.
#[allow(clippy::too_many_lines)]
fn point(
    c: &Ctx,
    s: &MapSignal,
    code: &str,
    via: &BTreeMap<String, Via>,
    names: &mut Names,
    out: &mut ForSkipper,
    added: &mut Vec<String>,
) {
    let name = s.name.as_str();
    let lname = name.to_ascii_lowercase();
    // A real point of the Skipper's by this name, ignoring case.
    let q = c
        .theirs
        .signals
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name));
    if s.device == "sim" {
        if let Some(q) = q {
            out.refused.push(format!(
                "{name}: the project has a placeholder (sim) point of this name, and the Skipper has a real {name} ({}, {}). Rename the placeholder, or delete its line to use the real point",
                q.device, q.point
            ));
        } else if name.len() <= NAME_MAX {
            // A placeholder the page wrote under a long name goes quietly:
            // the program's port is what has to change, and the deploy
            // says so.
            added.push(code.to_string());
        }
        return;
    }
    let by_name = c
        .theirs
        .devices
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(&s.device));
    let own;
    let v = match (via.get(&s.device.to_ascii_lowercase()), by_name) {
        (Some(v), _) => Some(v),
        // A device the project does not declare, named like one of the
        // Skipper's: the Skipper's.
        (None, Some(n)) => {
            own = Via::Exact {
                name: n.name.clone(),
                driver: n.driver.clone(),
                channels: None,
                counts: None,
            };
            Some(&own)
        }
        (None, None) => None,
    };
    if matches!(v, Some(Via::Refused)) {
        return;
    }
    // The point's address on its device's transport.
    let at = |channels: &Option<Channels>, driver: &str| match (channels, s.point.strip_prefix("ch:")) {
        (Some(ch), Some(c)) => ch
            .get(&c.to_ascii_uppercase())
            .and_then(|a| a.get(driver))
            .cloned(),
        (_, None) => Some(s.point.clone()),
        (None, Some(_)) => None,
    };
    match v {
        Some(Via::Exact {
            name: n,
            driver,
            channels,
            counts,
        }) => {
            let at = at(channels, driver);
            if let Some(why) = beyond_profile(s, *counts) {
                out.refused.push(format!("{name}: {why}"));
                return;
            }
            // A channel the unit does not have: no list can give it a
            // point, so it is refused, used or not.
            if channels.is_some()
                && at.is_none()
                && let Some(ch) = s.point.strip_prefix("ch:")
            {
                out.refused
                    .push(format!("{name}: {} has no channel {ch}", s.device));
                return;
            }
            // The Skipper's point this one is: its own, under its name, or
            // the one on its channel, which takes the project's name.
            let theirs = if let Some(q) = q {
                let same = q.device.eq_ignore_ascii_case(n)
                    && q.dir == s.dir
                    && at.as_deref().map(|a| canon(driver, a)) == Some(canon(driver, &q.point));
                if !same {
                    out.refused.push(clash(s, at.as_deref(), q));
                    names
                        .dropped
                        .insert((q.device.to_ascii_lowercase(), q.name.to_ascii_lowercase()));
                    // The point on its own channel still takes the
                    // project's name, so the map shows where it is.
                    if let Some(p) = at.as_ref().and_then(|at| {
                        c.theirs.signals.iter().find(|p| {
                            p.dir == s.dir
                                && p.device.eq_ignore_ascii_case(n)
                                && canon(driver, &p.point) == canon(driver, at)
                        })
                    }) {
                        names
                            .points
                            .entry((n.to_ascii_lowercase(), p.name.to_ascii_lowercase()))
                            .or_insert_with(|| name.to_string());
                    }
                    return;
                }
                Some(q)
            } else {
                at.as_ref().and_then(|at| {
                    c.theirs.signals.iter().find(|p| {
                        p.dir == s.dir
                            && p.device.eq_ignore_ascii_case(n)
                            && canon(driver, &p.point) == canon(driver, at)
                    })
                })
            };
            if let Some(p) = theirs {
                if name.len() > NAME_MAX {
                    too_long(name, out);
                    return;
                }
                let key = (n.to_ascii_lowercase(), p.name.to_ascii_lowercase());
                match names.points.get(&key) {
                    Some(first) if !first.eq_ignore_ascii_case(name) => out.refused.push(format!(
                        "{name} and {first} are on one channel of {}. Give each point its own channel",
                        s.device
                    )),
                    _ if !s.ty.eq_ignore_ascii_case(&p.ty) => out.refused.push(format!(
                        "{name} is {} in the project, and the Skipper's point on that channel of {} ({}) is {}. Give {name} the type {} in the project's I/O list",
                        s.ty, s.device, p.point, p.ty, p.ty
                    )),
                    _ => {
                        // The project's options go with its name; on a
                        // bool a Skipper takes only `unit=` and `wired=`.
                        let bool_point = s.ty.eq_ignore_ascii_case("bool");
                        let mut opts = Vec::new();
                        for t in &s.tail {
                            let k = t.split_once('=').map_or(t.as_str(), |(k, _)| k);
                            if bool_point && !matches!(k, "unit" | "wired") && SHOWN.contains(&k) {
                                out.notes.push(format!(
                                    "{name}: {k}= is left out of the list sent, because a Skipper shows a range and limits only on int and real points."
                                ));
                            } else {
                                opts.push(t.clone());
                            }
                        }
                        names.opts.insert(key.clone(), opts);
                        names.points.insert(key, name.to_string());
                    }
                }
            } else {
                out.notes.push(format!(
                    "{name} is left out: its device is the Skipper's {n}, whose points are its own."
                ));
                out.held.push((
                    lname,
                    format!(
                        "{name} is on {} ({}), where the Skipper's list for {n} has no point. Add that line to the Skipper's own I/O list first (that restarts the Skipper, which comes back stopped), then deploy again",
                        s.device,
                        channel(s, at.as_deref())
                    ),
                ));
            }
        }
        Some(Via::Foreign { why }) => {
            if let Some(q) = q {
                out.refused.push(clash(s, None, q));
            } else {
                // Its lines cannot go to the Skipper and must not be
                // dropped from the project's list: no deploy.
                out.refused.push(format!("{name}: {why}"));
            }
        }
        Some(Via::New {
            driver,
            channels,
            counts,
            name: device,
            ..
        }) => {
            let at = at(channels, driver);
            if let Some(why) = beyond_profile(s, *counts) {
                out.refused.push(format!("{name}: {why}"));
                return;
            }
            if let Some(q) = q {
                out.refused.push(clash(s, at.as_deref(), q));
                names
                    .dropped
                    .insert((q.device.to_ascii_lowercase(), q.name.to_ascii_lowercase()));
                return;
            }
            if name.len() > NAME_MAX {
                too_long(name, out);
                return;
            }
            let Some(at) = at else {
                let c = s.point.strip_prefix("ch:").unwrap_or(&s.point);
                out.refused
                    .push(format!("{name}: {} has no channel {c}", s.device));
                return;
            };
            let dir = if s.dir == "in" { "in " } else { "out" };
            let mut line = format!("{dir} {name} {} {device} {at}", s.ty);
            for t in &s.tail {
                line.push(' ');
                line.push_str(t);
            }
            added.push(line);
        }
        Some(Via::Refused) => {}
        None => {
            // A point on a device the project does not declare (the
            // Skipper says which).
            if let Some(q) = q {
                out.refused.push(clash(s, None, q));
                names
                    .dropped
                    .insert((q.device.to_ascii_lowercase(), q.name.to_ascii_lowercase()));
            } else if name.len() > NAME_MAX {
                too_long(name, out);
            } else {
                added.push(code.to_string());
            }
        }
    }
}

fn too_long(name: &str, out: &mut ForSkipper) {
    out.refused.push(format!(
        "{name}: a Skipper names a point in at most {NAME_MAX} characters, and this is {}. Give it a shorter name",
        name.len()
    ));
}

// ---- located I/O ----

/// Where a point sits in the Skipper's process image (the rule is
/// `helmsman_nodecore::iomap`'s, "The process image"): a direction, the
/// bytes it takes and, for a bool, its bit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    name: String,
    input: bool,
    byte: usize,
    len: usize,
    bit: Option<usize>,
}

/// Bytes of a device's bool window, devices a Skipper drives, and where
/// the numeric area of a direction starts and ends.
const WINDOW: usize = 4;
const DEVICES: usize = 16;
const NUM_BASE: usize = DEVICES * WINDOW;
const IMAGE: usize = NUM_BASE + 128;

/// The ST address of a place, as the Skipper lists it (`%IX0.0`, `%QW32`).
fn st(p: &Place) -> String {
    let a = if p.input { 'I' } else { 'Q' };
    match (p.bit, p.len) {
        (Some(bit), _) => format!("%{a}X{}.{bit}", p.byte),
        (None, 2) => format!("%{a}W{}", p.byte / 2),
        _ => format!("%{a}D{}", p.byte / 4),
    }
}

/// A point's place on its device: a bool's bit number, or a numeric
/// slot of 2 or 4 bytes. `None` for an address this does not know.
fn slot(driver: &str, ty: &str, dir: &str, at: &str) -> Option<(bool, usize)> {
    let parts: Vec<&str> = at.split(':').collect();
    let width = |f: &str| match f {
        "u8" | "i8" | "u16" | "i16" => Some(2),
        "u32" | "u32sw" | "i32" | "i32sw" | "f32" | "f32sw" => Some(4),
        _ => None,
    };
    let n = |t: &str| {
        t.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| t.parse::<usize>().ok())
            .flatten()
    };
    match (driver, ty, parts.as_slice()) {
        ("modbus-tcp", "bool", [t @ ("di" | "coil"), a]) if (*t == "di") == (dir == "in") => {
            n(a).map(|a| (true, a))
        }
        ("modbus-tcp", "int" | "real", [t @ ("hr" | "ir"), _a])
            if (*t == "ir") == (dir == "in") || *t == "hr" =>
        {
            Some((false, 2))
        }
        ("modbus-tcp", "int" | "real", [t @ ("hr" | "ir"), _a, f])
            if (*t == "ir") == (dir == "in") || *t == "hr" =>
        {
            width(f).map(|w| (false, w))
        }
        ("enip-io", "bool", [t @ ("di" | "do"), a]) if (*t == "di") == (dir == "in") => {
            n(a).map(|a| (true, a))
        }
        ("enip-io", "bool", [t @ ("in" | "out"), a]) if (*t == "in") == (dir == "in") => {
            let (b, bit) = a.split_once('.')?;
            Some((true, n(b)? * 8 + n(bit).filter(|x| *x < 8)?))
        }
        ("enip-io", "int" | "real", [t @ ("in" | "out"), _o, f]) if (*t == "in") == (dir == "in") => {
            width(f).map(|w| (false, w))
        }
        _ => None,
    }
}

/// Every point of a map in the image, or `None` when it cannot be worked
/// out here (an address, device or count this does not know).
fn layout(map: &str) -> Option<Vec<Place>> {
    let m = iomap::skim(map);
    if m.devices.len() > DEVICES {
        return None;
    }
    let mut out: Vec<Place> = Vec::new();
    let mut cursor = [NUM_BASE; 2];
    // The placeholders go last, from the top of each area.
    let mut sims: Vec<&MapSignal> = Vec::new();
    // The points in file order, a placeholder written `SIM` among them.
    let all: Vec<MapSignal> = map
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .filter_map(|code| {
            iomap::skim(code)
                .signals
                .into_iter()
                .next()
                .or_else(|| loud_sim(code))
        })
        .collect();
    for s in &all {
        let input = s.dir == "in";
        if s.device.eq_ignore_ascii_case("sim") {
            sims.push(s);
            continue;
        }
        let k = m.devices.iter().position(|d| d.name == s.device)?;
        let (bool_n, width) = slot(&m.devices[k].driver, &s.ty, &s.dir, &s.point)?;
        let d = usize::from(!input);
        if s.ty == "bool" {
            if width >= WINDOW * 8 {
                return None;
            }
            out.push(Place {
                name: s.name.to_ascii_lowercase(),
                input,
                byte: k * WINDOW + width / 8,
                len: 1,
                bit: Some(width % 8),
            });
        } else {
            let _ = bool_n;
            let start = cursor[d].next_multiple_of(width);
            if start + width > IMAGE {
                return None;
            }
            cursor[d] = start + width;
            out.push(Place {
                name: s.name.to_ascii_lowercase(),
                input,
                byte: start,
                len: width,
                bit: None,
            });
        }
    }
    let (mut bools, mut top) = ([0usize; 2], [IMAGE; 2]);
    for s in sims {
        let input = s.dir == "in";
        let d = usize::from(!input);
        if s.ty == "bool" {
            let k = bools[d];
            bools[d] += 1;
            let window = (DEVICES - 1)
                .checked_sub(k / (WINDOW * 8))
                .filter(|w| *w >= m.devices.len())?;
            let n = k % (WINDOW * 8);
            out.push(Place {
                name: s.name.to_ascii_lowercase(),
                input,
                byte: window * WINDOW + n / 8,
                len: 1,
                bit: Some(n % 8),
            });
        } else {
            let start = top[d].checked_sub(4)?;
            if start < cursor[d].next_multiple_of(4) {
                return None;
            }
            top[d] = start;
            out.push(Place {
                name: s.name.to_ascii_lowercase(),
                input,
                byte: start,
                len: 4,
                bit: None,
            });
        }
    }
    Some(out)
}

/// The direct addresses a program uses (`%IX0.0`, `%QW2`, ...): not those
/// in comments or strings (the language's own tokens), each once, upper
/// case, with the bytes they cover.
fn direct_addresses(program: &str) -> Vec<(String, Place)> {
    let mut out: Vec<(String, Place)> = Vec::new();
    for d in helmsman_iec::ast::direct_addresses(program) {
        let text = format!("%{}", d.to_ascii_uppercase());
        if out.iter().any(|(x, _)| *x == text) {
            continue;
        }
        if let Some(place) = place_of(&text) {
            out.push((text, place));
        }
    }
    out
}

/// The place a direct address (`%IX0.0`) names.
fn place_of(text: &str) -> Option<Place> {
    let rest = text.strip_prefix('%')?;
    let mut chars = rest.chars();
    let input = match chars.next()? {
        'I' => true,
        'Q' => false,
        _ => return None,
    };
    let rest = chars.as_str();
    let size = rest.chars().next().filter(|c| "XBWDL".contains(*c));
    let rest = size.map_or(rest, |_| &rest[1..]);
    let (num, bit) = match rest.split_once('.') {
        Some((n, b)) => (n, Some(b.parse::<usize>().ok()?)),
        None => (rest, None),
    };
    let n = num.parse::<usize>().ok()?;
    let (byte, len, bit) = match (size, bit) {
        (Some('X') | None, Some(b)) => (n, 1, Some(b)),
        (Some('B'), None) => (n, 1, None),
        (Some('W'), None) => (n * 2, 2, None),
        (Some('D'), None) => (n * 4, 4, None),
        (Some('L'), None) => (n * 8, 8, None),
        _ => return None,
    };
    Some(Place {
        name: text.to_string(),
        input,
        byte,
        len,
        bit,
    })
}

/// The points of `layout` that a direct address touches, by name.
fn touched(layout: &[Place], a: &Place) -> Vec<String> {
    let mut v: Vec<String> = layout
        .iter()
        .filter(|p| {
            p.input == a.input
                && p.byte < a.byte + a.len
                && a.byte < p.byte + p.len
                && (p.bit.is_none() || a.bit.is_none() || p.bit == a.bit)
        })
        .map(|p| p.name.clone())
        .collect();
    v.sort();
    v
}

/// Why a program with direct addresses (`%IX0.0`, `%QW2`) cannot go with
/// the list `sent` to a Skipper, when the project's own list `project`
/// puts its points elsewhere: its addresses are read where the project's
/// own list puts them. `None` when it has none, when the two lists lay
/// the points out alike, or when they are the same list.
#[must_use]
pub fn located_refusal(program: &str, project: &str, sent: &str) -> Option<String> {
    let used = direct_addresses(program);
    if used.is_empty() || project.trim() == sent.trim() {
        return None;
    }
    let names: Vec<&str> = used.iter().map(|(t, _)| t.as_str()).collect();
    let names = names.join(", ");
    let (Some(own), Some(sends)) = (layout(project), layout(sent)) else {
        return Some(format!(
            "Not deployed: the program uses the direct address {names}, and where the I/O list to send puts the points cannot be worked out here, so it is only sent when it is the project's own list. Deploy the project's list as it is, or use the points by name."
        ));
    };
    let mut why: Vec<String> = Vec::new();
    for p in &own {
        match sends.iter().find(|q| q.name == p.name) {
            Some(q) if q == p => {}
            Some(q) => why.push(format!("{} moves from {} to {}", p.name, st(p), st(q))),
            None => why.push(format!("{} is not in it", p.name)),
        }
    }
    for (t, a) in &used {
        if touched(&own, a) != touched(&sends, a) {
            let of = |l: Vec<String>| {
                if l.is_empty() {
                    "has no point".to_string()
                } else {
                    format!("is {}", l.join(" and "))
                }
            };
            why.push(format!(
                "{t} {} in the project's list and {} in the list to send",
                of(touched(&own, a)),
                of(touched(&sends, a))
            ));
        }
    }
    (!why.is_empty()).then(|| {
        format!(
            "Not deployed: the program uses the direct address {names}, which is read where the project's own I/O list puts its points, and the list to send puts them elsewhere ({}). Use the points by name, or make the Skipper's list the project's own.",
            why.join("; ")
        )
    })
}
