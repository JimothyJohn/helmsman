//! What a node says about itself, in the box API's shapes. The firmware
//! fills a [`NodeView`] from its counters each scan; these functions
//! render it. Field names are the box's
//! (`crates/helmsman-plc/src/api/render.rs`, `mod.rs`), and the canvas's
//! tests parse both, so a node and a box read the same to it.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Value as Json, json};

use crate::http::html_escape;
use crate::settings::{Net, Settings};

/// Smallest, mean, largest and 99th percentile of a set of times, µs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spread {
    pub min: f64,
    pub mean: f64,
    pub max: f64,
    pub p99: f64,
}

/// A module's scan load over its newest scans.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Timing {
    pub window: u64,
    pub exec: Spread,
    pub late: Spread,
}

/// A module's state, as the box names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Starting,
    Running,
    Held,
    Stopped,
    Faulted(String),
}

/// The one module a node runs.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleView {
    pub name: String,
    pub scan_ms: f64,
    pub state: State,
    pub scans: u64,
    pub overruns: u64,
    /// How long ago the last overrun was, ms.
    pub last_overrun_ms_ago: Option<u64>,
    pub timing: Option<Timing>,
    pub source: String,
}

/// A signal's value: a node's points are booleans, integers and reals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SignalValue {
    Bool(bool),
    Int(i64),
    Real(f64),
}

/// One named point as the canvas lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalView {
    pub name: String,
    /// `in` or `out`.
    pub dir: &'static str,
    pub value: Option<SignalValue>,
    /// `good`, `bad` or `stale`.
    pub quality: &'static str,
    pub point_error: Option<String>,
    /// A sim point (a placeholder held in memory, on no device).
    pub sim: bool,
}

/// One shared value (a `share` line of the map) as `GET /api/io_map` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShareView {
    pub name: String,
    /// `bool`, `int` or `real`.
    pub ty: &'static str,
    /// Where another controller finds it: `hr:0`, `ir:4:f32`, `coil:0`.
    pub address: String,
    /// Another controller may write it: a `VAR_INPUT` of the running
    /// program, in a coil or holding table.
    pub writable: bool,
    /// The program has a variable of that name; a share with none reads
    /// as 0 or false.
    pub bound: bool,
    pub value: Option<SignalValue>,
}

/// One shared value as an outside HMI or controller needs it to read and
/// write the node over Modbus TCP: a row of the register list
/// (`GET /registers`, `/api/registers`, `/api/registers.csv`).
#[derive(Debug, Clone, PartialEq)]
pub struct Register {
    pub name: String,
    /// `coil`, `di`, `hr` or `ir`.
    pub table: &'static str,
    /// The 0-based address a request carries (App §4.4).
    pub address: u16,
    /// Coils, bits or registers it takes: 2 for a 32-bit format.
    pub count: u16,
    /// `bool`, `int` or `real`.
    pub ty: &'static str,
    /// `bit` for a bool, else the register format (`u16`, `f32sw`, ...).
    pub format: String,
    pub unit: Option<String>,
    /// The least and the most it is shown at, and may be written to.
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub decimals: Option<u8>,
    /// `read`, `read/write` or `locked`.
    pub access: &'static str,
    /// The running program has a variable of that name.
    pub bound: bool,
    /// How `PUT /api/registers/{name}` takes a write: `open`, `token` (a
    /// locked value the program takes as an input), or `None`.
    pub write: Option<&'static str>,
    /// What it holds now.
    pub value: Option<SignalValue>,
}

impl Register {
    /// The function codes that read it.
    #[must_use]
    pub fn read_fc(&self) -> &'static str {
        match self.table {
            "coil" => "1",
            "di" => "2",
            "hr" => "3",
            _ => "4",
        }
    }

    /// The function codes that write it, when it may be written.
    #[must_use]
    pub fn write_fc(&self) -> &'static str {
        match (self.access, self.table) {
            ("read/write", "coil") => "5, 15",
            ("read/write", "hr") if self.count == 2 => "16",
            ("read/write", "hr") => "6, 16",
            _ => "",
        }
    }
}

/// The node's register list: its map's `share` lines, in map order, with
/// what the running program makes of each. Empty when the map does not
/// parse or shares nothing.
#[must_use]
pub fn registers(view: &NodeView) -> Vec<Register> {
    let Ok(map) = crate::iomap::parse(&view.io_map) else {
        return Vec::new();
    };
    map.shares
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let live = view.shares.get(k).filter(|v| v.name == s.name);
            let writable = live.is_some_and(|v| v.writable);
            let token = s.token();
            Register {
                name: s.name.clone(),
                table: s.table.word(),
                address: s.addr,
                count: s.words(),
                ty: s.ty.word(),
                format: if s.fmt.is_none() {
                    String::from("bit")
                } else {
                    String::from(token.splitn(3, ':').nth(2).unwrap_or("u16"))
                },
                unit: s.unit.clone(),
                min: s.show.min,
                max: s.show.max,
                decimals: s.show.decimals,
                access: match (s.locked, writable) {
                    (true, _) => "locked",
                    (false, true) => "read/write",
                    (false, false) => "read",
                },
                bound: live.is_some_and(|v| v.bound),
                write: match (writable && s.writable_table(), s.locked) {
                    (true, false) => Some("open"),
                    (true, true) => Some("token"),
                    (false, _) => None,
                },
                value: live.and_then(|v| v.value),
            }
        })
        .collect()
}

/// `GET /api/registers`.
#[must_use]
pub fn registers_json(view: &NodeView) -> Json {
    let rows: Vec<Json> = registers(view)
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "table": r.table,
                "address": r.address,
                "number": u32::from(r.address) + 1,
                "count": r.count,
                "type": r.ty,
                "format": r.format,
                "unit": r.unit,
                "min": r.min,
                "max": r.max,
                "decimals": r.decimals,
                "access": r.access,
                "bound": r.bound,
                "write": r.write,
                "value": held(r.value),
                "read_fc": r.read_fc(),
                "write_fc": r.write_fc(),
            })
        })
        .collect();
    json!({
        "modbus_port": if rows.is_empty() { Json::Null } else { json!(crate::modbus_server::PORT) },
        "registers": rows,
    })
}

/// One CSV field: quoted when it holds a comma, a quote or a line end.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        alloc::format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        String::from(text)
    }
}

/// `GET /api/registers.csv`: the register list for an HMI tool to import,
/// one row a shared value under one header row.
#[must_use]
pub fn registers_csv(view: &NodeView) -> String {
    let number = |x: Option<f64>| x.map_or_else(String::new, |x| alloc::format!("{x}"));
    let mut out = String::from(
        "name,table,address,number,count,type,format,unit,min,max,decimals,access,read_fc,write_fc\r\n",
    );
    for r in registers(view) {
        let fields = [
            csv_field(&r.name),
            String::from(r.table),
            alloc::format!("{}", r.address),
            alloc::format!("{}", u32::from(r.address) + 1),
            alloc::format!("{}", r.count),
            String::from(r.ty),
            csv_field(&r.format),
            csv_field(r.unit.as_deref().unwrap_or("")),
            number(r.min),
            number(r.max),
            r.decimals.map_or_else(String::new, |d| alloc::format!("{d}")),
            String::from(r.access),
            csv_field(r.read_fc()),
            csv_field(r.write_fc()),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

/// `GET /registers`: the register list as a page to read and print.
#[must_use]
pub fn registers_page(view: &NodeView) -> String {
    use crate::http::html_escape as esc;
    let rows = registers(view);
    let mut body = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Shared values</title><style>body{font:16px system-ui,sans-serif;margin:1.5rem}\
         table{border-collapse:collapse}th,td{border:1px solid #999;padding:.3rem .6rem;text-align:left}\
         </style></head><body><h1>Shared values</h1>",
    );
    if rows.is_empty() && !view.io_map.trim().is_empty() && crate::iomap::parse(&view.io_map).is_err() {
        body.push_str(
            "<p>The shared values cannot be listed: this Skipper's I/O list does not read as one, so nothing \
             of it is shown here. Nothing was changed. Save the I/O list again from Helmsman, which names the \
             line that is wrong.</p></body></html>",
        );
        return body;
    }
    if rows.is_empty() {
        body.push_str(
            "<p>This Skipper shares no values yet. A <code>share</code> line in its I/O list puts a value \
             here for an HMI or another controller to read.</p></body></html>",
        );
        return body;
    }
    let _ = core::fmt::Write::write_fmt(
        &mut body,
        format_args!(
            "<p>Modbus TCP, port {}, any unit id. Addresses start at 0, as a request carries them; the number \
             is the address plus one, as some tools count. A 32-bit value takes two registers, the high word \
             first (the low word first where the format ends in sw), and is written whole. A write below Min \
             or above Max is refused with exception 03 and nothing of that request is written. A value marked \
             locked can be read; a write to it over Modbus is refused with exception 02. \
             <a href=\"/api/registers.csv\">Download as CSV</a>. \
             <a href=\"/writes\">Who has changed these values</a>.</p>\
             <table><tr><th>Name</th><th>Table</th><th>Address</th><th>Number</th><th>Count</th><th>Type</th>\
             <th>Format</th><th>Unit</th><th>Min</th><th>Max</th><th>Access</th><th>Read with</th>\
             <th>Write with</th></tr>",
            crate::modbus_server::PORT
        ),
    );
    let number = |x: Option<f64>| x.map_or_else(String::new, |x| alloc::format!("{x}"));
    for r in rows {
        let _ = core::fmt::Write::write_fmt(
            &mut body,
            format_args!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
                 <td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&r.name),
                r.table,
                r.address,
                u32::from(r.address) + 1,
                r.count,
                r.ty,
                esc(&r.format),
                esc(r.unit.as_deref().unwrap_or("")),
                number(r.min),
                number(r.max),
                r.access,
                r.read_fc(),
                r.write_fc(),
            ),
        );
    }
    body.push_str("</table></body></html>");
    body
}

/// One fieldbus link as the canvas lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub name: String,
    /// `up`, `down` or `unknown`.
    pub state: &'static str,
    pub error: Option<String>,
    pub address: Option<String>,
}

/// Everything the node knows about itself right now.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeView {
    pub module: Option<ModuleView>,
    pub signals: Vec<SignalView>,
    pub devices: Vec<DeviceView>,
    /// The live view's publication count and time, as the box's.
    pub seq: u64,
    pub at_ms: u64,
    pub uptime_ms: u64,
    /// Wall clock minus uptime, in ms: set by `PUT /api/time`, `None`
    /// from boot until a client sets it. Held in RAM only.
    pub clock_offset_ms: Option<u64>,
    pub heap_used: usize,
    pub heap_peak: usize,
    pub heap_size: usize,
    /// A second, external heap region (PSRAM) where the board has one:
    /// `(size, used)` in bytes. `heap_used` and `heap_size` are then the
    /// internal region's, and `heap_peak` is the most ever in use across
    /// both, so a peak above `heap_size` says a compile spilled over.
    pub heap_external: Option<(usize, usize)>,
    pub mac: [u8; 6],
    pub ip: Option<[u8; 4]>,
    pub link_up: bool,
    pub version: &'static str,
    pub board: &'static str,
    /// The I/O map text, for `GET /api/io_map`.
    pub io_map: String,
    /// The map's shared values with their live values, in map order. The
    /// node serves Modbus TCP ([`crate::modbus_server::PORT`]) while this
    /// is not empty.
    pub shares: Vec<ShareView>,
    /// The board drives one Modbus TCP block only (the ESP32 nodes): a
    /// map it is given must pass [`crate::iomap::IoMap::one_block`].
    pub one_block: bool,
    /// The comms check ([`crate::check`]): the last one run or the one
    /// running. `None` on a board that does not check, which saves a map
    /// unasked as it always did.
    pub check: Option<crate::check::Check>,
    /// The firmware half (`GET /api/firmware`); `None` on a board that
    /// cannot update itself over the network.
    pub firmware: Option<crate::ota::status::Firmware>,
    /// A Stop on this node survives any restart: it is written down
    /// before the reply, and no boot starts the program.
    pub keeps_stop: bool,
    /// Why the program is stopped, while it is.
    pub stopped: Option<crate::runstate::Stopped>,
    /// Why the stored I/O list cannot run here, if it cannot.
    pub map_error: Option<String>,
}

impl NodeView {
    /// Unix time in ms at node uptime `at_ms`, once the clock is set.
    #[must_use]
    pub fn unix_ms_at(&self, at_ms: u64) -> Option<u64> {
        self.clock_offset_ms.map(|o| o.saturating_add(at_ms))
    }

    /// The node's id: the MAC's hex, which is stable and already public
    /// on the LAN.
    #[must_use]
    pub fn id(&self) -> String {
        let m = self.mac;
        format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            m[0], m[1], m[2], m[3], m[4], m[5]
        )
    }
}

fn spread(s: Spread) -> Json {
    json!({ "min": s.min, "mean": s.mean, "max": s.max, "p99": s.p99 })
}

fn status(state: &State) -> Json {
    match state {
        State::Starting => json!({ "state": "starting" }),
        State::Running => json!({ "state": "running" }),
        State::Held => json!({ "state": "held" }),
        State::Stopped => json!({ "state": "stopped" }),
        State::Faulted(text) => json!({ "state": "faulted", "fault": { "text": text } }),
    }
}

/// A module's summary, as `GET /api/modules` lists it.
#[must_use]
pub fn module(m: &ModuleView) -> Json {
    json!({
        "name": m.name,
        "origin": "node",
        "scan_ms": m.scan_ms,
        "status": status(&m.state),
        "stats": {
            "scans": m.scans,
            "overruns": m.overruns,
            "held": 0,
            "last_overrun_ms_ago": m.last_overrun_ms_ago,
        },
        "timing": m.timing.map_or(Json::Null, |t| json!({
            "window": t.window,
            "exec_us": spread(t.exec),
            "late_us": spread(t.late),
        })),
        "has_manifest": false,
    })
}

/// `GET /api/modules`.
#[must_use]
pub fn modules(view: &NodeView) -> Json {
    Json::Array(view.module.iter().map(module).collect())
}

/// `GET /api/modules/{name}`: the summary with the source; a node has no
/// ports beyond its located variables and no manifest.
#[must_use]
pub fn module_detail(m: &ModuleView) -> Json {
    let mut j = module(m);
    j["ports"] = Json::Array(Vec::new());
    j["source"] = json!(m.source);
    j["manifest"] = Json::Null;
    j
}

/// A shared value as a screen shows it: a real through the shortest text
/// of the 32 bits the node holds it in, so 0.1 reads 0.1 and not those
/// bits' digits as an f64 (the write log says a value the same way).
fn held(v: Option<SignalValue>) -> Json {
    match v {
        #[allow(clippy::cast_possible_truncation)] // every real on a node is 32 bits
        Some(SignalValue::Real(x)) if x.is_finite() => (x as f32)
            .to_string()
            .parse::<f64>()
            .map_or(Json::Null, |f| json!(f)),
        other => value(other),
    }
}

fn value(v: Option<SignalValue>) -> Json {
    match v {
        Some(SignalValue::Bool(b)) => json!(b),
        Some(SignalValue::Int(i)) => json!(i),
        // A real that is not finite has no JSON number: null, as a box says it.
        Some(SignalValue::Real(x)) => json!(x),
        None => Json::Null,
    }
}

/// `GET /api/signals`, and the `signals` of a values event.
#[must_use]
pub fn signals(view: &NodeView) -> Json {
    // The unit and the display options come from the map's text; a view
    // with no readable map lists its signals without them.
    let map = crate::iomap::parse(&view.io_map).ok();
    Json::Array(
        view.signals
            .iter()
            .map(|s| {
                let point = map
                    .as_ref()
                    .and_then(|m| m.points.iter().find(|p| p.name.eq_ignore_ascii_case(&s.name)));
                let show = point.map(|p| p.show).unwrap_or_default();
                json!({
                    "name": s.name,
                    "unit": point.and_then(|p| p.unit.as_deref()),
                    "min": show.min,
                    "max": show.max,
                    "lo_warn": show.lo_warn,
                    "hi_warn": show.hi_warn,
                    "lo_alarm": show.lo_alarm,
                    "hi_alarm": show.hi_alarm,
                    "decimals": show.decimals,
                    "dir": s.dir,
                    "value": value(s.value),
                    "quality": s.quality,
                    "point_error": s.point_error,
                    "forced": false,
                    "sim": s.sim,
                })
            })
            .collect(),
    )
}

/// `GET /api/devices`.
#[must_use]
pub fn devices(view: &NodeView) -> Json {
    Json::Array(
        view.devices
            .iter()
            .map(|d| {
                let mut j = json!({ "name": d.name, "state": d.state });
                if let Some(e) = &d.error {
                    j["error"] = json!(e);
                }
                if let Some(a) = &d.address {
                    j["address"] = json!(a);
                }
                j
            })
            .collect(),
    )
}

/// `GET /api/io_map`.
#[must_use]
pub fn io_map(view: &NodeView) -> Json {
    let mut j = json!({
        "snapshot": "node",
        "text": view.io_map,
        "error": view.map_error,
        "sha256": text_sha256(&view.io_map),
    });
    // The values this node shares on its own Modbus TCP tables (a box's
    // reply has none): the server is on exactly when there are some.
    j["modbus_port"] = if view.shares.is_empty() {
        Json::Null
    } else {
        json!(crate::modbus_server::PORT)
    };
    // As the register list says it: a locked share is not `read/write`
    // to anyone on the Modbus port, whatever the program takes.
    let listed = registers(view);
    j["shares"] = Json::Array(
        view.shares
            .iter()
            .map(|s| {
                let locked = listed.iter().any(|r| r.name == s.name && r.access == "locked");
                json!({
                    "name": s.name,
                    "type": s.ty,
                    "address": s.address,
                    "access": if locked { "locked" } else if s.writable { "read/write" } else { "read" },
                    "bound": s.bound,
                    "value": value(s.value),
                })
            })
            .collect(),
    );
    // Where each point sits in the program's process image (`%IX0.0`,
    // `%ID16`): a box's reply has no such field and a reader that does
    // not know it ignores it.
    if let Ok(map) = crate::iomap::parse(&view.io_map) {
        j["image"] = Json::Array(
            map.layout()
                .into_iter()
                .map(|(name, dir, address)| json!({ "name": name, "dir": dir.area().to_string(), "address": address }))
                .collect(),
        );
    }
    j
}

/// Lowercase hex of the SHA-256 of `text`'s bytes: what `GET /api/io_map`
/// says as `sha256`, and what `POST /api/deploy` checks its base against.
#[must_use]
pub fn text_sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let d: [u8; 32] = Sha256::digest(text.as_bytes()).into();
    crate::ota::request::encode_hex32(&d)
}

/// The `values` event the canvas's live view is built from.
#[must_use]
pub fn values_event(view: &NodeView) -> Json {
    json!({
        "seq": view.seq,
        "at_ms": view.at_ms,
        "at_unix_ms": view.unix_ms_at(view.at_ms),
        "signals": signals(view),
        "modules": modules(view),
        "outputs": [],
        "forces": [],
    })
}

/// `GET /api/site`: the box's shape, with no peers (a node lists none).
#[must_use]
pub fn site(view: &NodeView, settings: &Settings) -> Json {
    let (mut running, mut held, mut faulted, mut stopped) = (0, 0, 0, 0);
    if let Some(m) = &view.module {
        match m.state {
            State::Running => running += 1,
            State::Held => held += 1,
            State::Faulted(_) => faulted += 1,
            State::Stopped => stopped += 1,
            State::Starting => {}
        }
    }
    let (mut up, mut down, mut unknown) = (0, 0, 0);
    for d in &view.devices {
        match d.state {
            "up" => up += 1,
            "down" => down += 1,
            _ => unknown += 1,
        }
    }
    json!({
        "site": settings.site,
        "self": {
            "id": view.id(),
            "name": settings.name,
            "api_port": settings.api_port,
            "version": view.version,
            "kind": "node",
            "status": {
                "published": view.seq > 0,
                "modules": view.module.iter().count(),
                "running": running,
                "held": held,
                "faulted": faulted,
                "stopped": stopped,
                "devices": { "up": up, "down": down, "unknown": unknown },
            },
        },
        "peers": [],
        "max_peers": 0,
        "dropped": {},
    })
}

fn ip_text(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

fn net_json(net: Net) -> Json {
    match net {
        Net::Dhcp => json!({ "mode": "dhcp" }),
        Net::Static { ip, prefix, gateway } => json!({
            "mode": "static", "ip": ip_text(ip), "prefix": prefix, "gateway": ip_text(gateway),
        }),
    }
}

/// `GET /api/node`: the node itself, beyond what a box has.
#[must_use]
pub fn node(view: &NodeView, settings: &Settings) -> Json {
    let m = view.mac;
    let mut heap = json!({ "used": view.heap_used, "peak": view.heap_peak, "size": view.heap_size });
    if let Some((size, used)) = view.heap_external {
        heap["external"] = json!({ "used": used, "size": size });
    }
    json!({
        "id": view.id(),
        "name": settings.name,
        "site": settings.site,
        "board": view.board,
        "version": view.version,
        "uptime_ms": view.uptime_ms,
        "unix_ms": view.unix_ms_at(view.uptime_ms),
        "heap": heap,
        "mac": format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5]),
        "ip": view.ip.map(ip_text),
        "link": if view.link_up { "up" } else { "down" },
        "net": net_json(settings.net),
        "program_bytes": view.module.as_ref().map_or(0, |m| m.source.len()),
        "log_sink": settings.log_sink.map(|(ip, port)| format!("{}:{port}", ip_text(ip))),
        "keeps_stop": view.keeps_stop,
        "stopped": view.stopped.map(|s| json!({ "why": s.why.word(), "saved": s.saved })),
    })
}

/// `GET /api/settings`: the record without the token (only whether one is
/// set).
#[must_use]
pub fn settings_json(settings: &Settings) -> Json {
    json!({
        "net": net_json(settings.net),
        "name": settings.name,
        "site": settings.site,
        "token_set": !settings.token.is_empty(),
        "log_sink": settings.log_sink.map(|(ip, port)| format!("{}:{port}", ip_text(ip))),
        "api_port": settings.api_port,
        "pages": settings.pages,
    })
}

/// The `pages` of a form or a JSON body, one address a line (blank lines
/// skipped), each as a browser names it ([`crate::settings::page_origin`])
/// and a page given twice kept once. The limits are
/// [`Settings::validate`]'s.
fn parse_pages(text: &str) -> Result<Vec<String>, BadSettings> {
    let mut pages: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(page) = crate::settings::page_origin(line) else {
            return Err(BadSettings(format!(
                "pages: {line:?} is not a web page's address; give it as the browser shows it, starting with http:// or https://, such as https://192.168.3.10:8081"
            )));
        };
        if !pages.contains(&page) {
            pages.push(page);
        }
        // A long body is not read to its end once it names too many.
        if pages.len() > crate::settings::PAGES_MAX {
            return Err(BadSettings(crate::settings::Invalid::Pages.to_string()));
        }
    }
    Ok(pages)
}

/// Why a settings body was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadSettings(pub String);

fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut n = 0;
    for part in s.trim().split('.') {
        if n == 4 {
            return None;
        }
        out[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(out)
}

fn parse_sink(s: &str) -> Result<Option<([u8; 4], u16)>, BadSettings> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let (host, port) = s
        .rsplit_once(':')
        .ok_or_else(|| BadSettings("log sink: want ip:port".into()))?;
    let ip = parse_ip(host).ok_or_else(|| BadSettings("log sink: not an IPv4 address".into()))?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or_else(|| BadSettings("log sink: bad port".into()))?;
    Ok(Some((ip, port)))
}

/// Builds the settings a form or a JSON body asks for, field by field,
/// from `current`: a field left out keeps its value, and a blank token
/// keeps the token (a page never echoes it, so blank means "unchanged").
///
/// # Errors
/// The first field that does not parse or does not fit.
pub fn settings_from_pairs(current: &Settings, pairs: &[(String, String)]) -> Result<Settings, BadSettings> {
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    let mut s = current.clone();
    if let Some(mode) = get("mode") {
        s.net = match mode {
            "dhcp" => Net::Dhcp,
            "static" => {
                let ip = parse_ip(get("ip").unwrap_or(""))
                    .ok_or_else(|| BadSettings("static: ip is not an IPv4 address".into()))?;
                let prefix = get("prefix")
                    .map_or(Ok(crate::settings::FACTORY_PREFIX), str::parse::<u8>)
                    .ok()
                    .filter(|p| *p <= 32)
                    .ok_or_else(|| BadSettings("static: prefix must be 0 to 32".into()))?;
                let gateway = match get("gateway").filter(|g| !g.is_empty()) {
                    Some(g) => parse_ip(g)
                        .ok_or_else(|| BadSettings("static: gateway is not an IPv4 address".into()))?,
                    None => [0; 4],
                };
                Net::Static { ip, prefix, gateway }
            }
            other => return Err(BadSettings(format!("mode {other:?}: dhcp or static"))),
        };
    }
    if let Some(name) = get("name") {
        s.name = name.into();
    }
    if let Some(site) = get("site") {
        s.site = site.into();
    }
    if let Some(token) = get("token").filter(|t| !t.is_empty()) {
        s.token = token.into();
    }
    if let Some(sink) = get("log_sink") {
        s.log_sink = parse_sink(sink)?;
    }
    if let Some(port) = get("api_port").filter(|p| !p.is_empty()) {
        s.api_port = port
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| BadSettings("api_port: 1 to 65535".into()))?;
    }
    if let Some(pages) = pairs.iter().find(|(n, _)| n == "pages").map(|(_, v)| v.as_str()) {
        s.pages = parse_pages(pages)?;
    }
    s.validate().map_err(|e| BadSettings(e.to_string()))?;
    Ok(s)
}

/// A JSON settings body (`PUT /api/settings`) as pairs: strings and
/// numbers become text, `net` flattens to `mode`, `ip`, `prefix`,
/// `gateway`, `null` means blank, and a list of text (`pages`) is one
/// line an item.
#[must_use]
pub fn settings_pairs_from_json(j: &Json) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let text = |v: &Json| -> String {
        match v {
            Json::String(s) => s.clone(),
            Json::Null => String::new(),
            Json::Array(items) if items.iter().all(Json::is_string) => items
                .iter()
                .filter_map(Json::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            other => other.to_string(),
        }
    };
    if let Some(obj) = j.as_object() {
        for (k, v) in obj {
            if k == "net" {
                if let Some(net) = v.as_object() {
                    for (nk, nv) in net {
                        pairs.push((nk.clone(), text(nv)));
                    }
                }
            } else {
                pairs.push((k.clone(), text(v)));
            }
        }
    }
    pairs
}

/// The beacon a node multicasts when it has a site: the box's six lines
/// (`crates/helmsman-plc/src/site.rs`).
#[must_use]
pub fn beacon(view: &NodeView, settings: &Settings) -> String {
    format!(
        "helmsman-site 1\nsite {}\nid {}\nname {}\napi {}\nversion {}\n",
        settings.site,
        view.id(),
        if settings.name.is_empty() {
            "node"
        } else {
            &settings.name
        },
        settings.api_port,
        view.version
    )
}

/// The page's sentence about memory: the internal heap, and the second
/// region when the board has one.
fn heap_text(view: &NodeView) -> String {
    let external = view.heap_external.map_or(String::new(), |(size, used)| {
        format!(", and {used} of {size} bytes of external memory")
    });
    format!(
        "Heap {} of {} bytes (peak {}){external}",
        view.heap_used, view.heap_size, view.heap_peak
    )
}

/// The comms check as the page shows it: one line a device, and what
/// happens next.
fn check_html(c: &crate::check::Check, now_ms: u64) -> String {
    use core::fmt::Write as _;

    use crate::check::Verdict;
    let mut rows = String::new();
    for r in &c.rows {
        let said = match &r.verdict {
            Verdict::Waiting => String::from("waiting"),
            Verdict::Answered { ms } => format!("answered in {ms} ms"),
            Verdict::Failed(why) => format!("<b>no answer</b>: {}", html_escape(why)),
        };
        let _ = write!(
            rows,
            "<li><b>{}</b> {} ({}): {said}</li>",
            html_escape(&r.name),
            html_escape(&r.address),
            r.driver
        );
    }
    let next = if c.running {
        String::from("Asking the devices; this page reloads until they have all been asked.")
    } else {
        match c.allows(&c.text, now_ms) {
            Ok(()) => String::from("Every device answered this node. Save the map above to run it."),
            Err(why) => format!(
                "{}. The map is saved once every device in it answers.",
                html_escape(&why.to_string())
            ),
        }
    };
    format!("<h2>Device check</h2><ul>{rows}</ul><p class=\"notice\">{next}</p>")
}

/// The page's line about the deployed program.
fn module_html(view: &NodeView) -> String {
    view.module.as_ref().map_or_else(
        || String::from("<p>No program deployed.</p>"),
        |m| {
            let state = match &m.state {
                State::Faulted(t) => format!("faulted: {}", html_escape(t)),
                State::Running => "running".into(),
                State::Held => "held".into(),
                State::Stopped => "stopped".into(),
                State::Starting => "starting".into(),
            };
            format!(
                "<p><b>{}</b> {state}, every {} ms, {} scans, {} overruns.</p>",
                html_escape(&m.name),
                m.scan_ms,
                m.scans,
                m.overruns
            )
        },
    )
}

/// What the page's map form shows.
struct MapForm<'a> {
    text: &'a str,
    /// The tag that reloads the page while a check runs, or nothing.
    refresh: &'static str,
    /// The check's result as HTML, or nothing.
    check: String,
    button: &'static str,
}

/// While a check runs, and for as long as its result lets the map be
/// saved or says why not, the form holds the checked text and the page
/// lists who answered; otherwise it holds the map the node runs.
fn map_form(view: &NodeView) -> MapForm<'_> {
    let shown = view.check.as_ref().filter(|c| {
        !c.text.is_empty() && (c.running || view.uptime_ms.saturating_sub(c.done_ms) < crate::check::FRESH_MS)
    });
    MapForm {
        text: shown.map_or(view.io_map.as_str(), |c| c.text.as_str()),
        refresh: if shown.is_some_and(|c| c.running) {
            "<meta http-equiv=\"refresh\" content=\"2;url=/settings\">"
        } else {
            ""
        },
        check: shown.map_or_else(String::new, |c| check_html(c, view.uptime_ms)),
        button: match shown {
            Some(c) if c.allows(&c.text, view.uptime_ms).is_ok() => "Save this map and restart",
            _ if view.check.is_some() => "Check the devices",
            _ => "Save map and restart",
        },
    }
}

/// The settings form's list of pages that may send the tokenless writes
/// ([`Settings::pages`]), with what it means and its limits.
fn pages_field(settings: &Settings) -> String {
    format!(
        "<label>Pages that may control this Skipper without sign-in <textarea name=\"pages\" rows=\"4\" spellcheck=\"false\">{pages}</textarea></label>\
<p>One page address a line, as the browser shows it, such as <code>https://192.168.3.10:8081</code>: up to {max} pages, {chars} characters in all (about three addresses like <code>https://192.168.33.100:8081</code>). \
A web page on this list may stop the machine and change the values it shares for operators, with no token. {state} \
Panels and programs that are not web browsers, and anyone with the token, are not affected.</p>",
        pages = html_escape(&settings.pages.join("\n")),
        max = crate::settings::PAGES_MAX,
        chars = crate::settings::PAGES_CHARS,
        state = if settings.pages.is_empty() {
            "The list is empty, so no web page may."
        } else {
            "Any other web page may not."
        },
    )
}

/// The node's own page: what it is, how it is, and the settings form.
/// Plain HTML, no scripts, so it reads on a phone at the panel.
#[must_use]
pub fn settings_page(view: &NodeView, settings: &Settings, notice: Option<&str>) -> String {
    let (mode_dhcp, mode_static, ip, prefix, gateway) = match settings.net {
        Net::Dhcp => ("checked", "", String::new(), String::from("24"), String::new()),
        Net::Static { ip, prefix, gateway } => {
            ("", "checked", ip_text(ip), prefix.to_string(), ip_text(gateway))
        }
    };
    let module = module_html(view);
    let notice = notice.map_or(String::new(), |n| {
        format!("<p class=\"notice\">{}</p>", html_escape(n))
    });
    let MapForm {
        text: map_text,
        refresh,
        check,
        button: map_button,
    } = map_form(view);
    let sink = settings
        .log_sink
        .map_or(String::new(), |(ip, port)| format!("{}:{port}", ip_text(ip)));
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{refresh}\
<title>{name} (Helmsman node)</title>\
<style>body{{font:18px/1.5 system-ui,sans-serif;max-width:40rem;margin:2rem auto;padding:0 1rem;color:#222}}\
label{{display:block;margin:.6rem 0 .2rem}}input[type=text],input[type=password]{{width:100%;font-size:18px;padding:.4rem}}\
textarea{{width:100%;font:16px/1.4 ui-monospace,monospace;padding:.4rem}}\
button{{font-size:18px;padding:.5rem 1rem;margin-top:1rem}}.notice{{background:#eef;padding:.6rem}}\
code{{background:#f4f4f4;padding:0 .3rem}}</style></head><body>\
<h1>{name}</h1>\
<p>Helmsman node {version} on a {board}. Up {up} s. {heap}. \
Link {link}{ip}.</p>\
{module}\
{notice}\
<h2>Settings</h2>\
<form method=\"post\" action=\"/settings\">\
<label>Name <input type=\"text\" name=\"name\" value=\"{name_attr}\" maxlength=\"32\"></label>\
<label>Site (blank: announce nothing) <input type=\"text\" name=\"site\" value=\"{site}\" maxlength=\"32\"></label>\
<p>Address: <label><input type=\"radio\" name=\"mode\" value=\"dhcp\" {mode_dhcp}> DHCP</label>\
<label><input type=\"radio\" name=\"mode\" value=\"static\" {mode_static}> Static</label></p>\
<label>IP <input type=\"text\" name=\"ip\" value=\"{ip_v}\"></label>\
<label>Prefix length <input type=\"text\" name=\"prefix\" value=\"{prefix}\"></label>\
<label>Gateway <input type=\"text\" name=\"gateway\" value=\"{gateway}\"></label>\
<label>Log sink (ip:port, blank for none) <input type=\"text\" name=\"log_sink\" value=\"{sink}\"></label>\
<label>API token (blank keeps the current one{token_state}) <input type=\"text\" name=\"token\" value=\"\" maxlength=\"64\" autocomplete=\"off\"></label>\
<label>API port <input type=\"text\" name=\"api_port\" value=\"{api_port}\"></label>\
{pages}\
<label>Current API token (needed to save once one is set) <input type=\"password\" name=\"auth\" value=\"\" maxlength=\"64\" autocomplete=\"off\"></label>\
<button type=\"submit\">Save and restart</button>\
</form>\
<h2>I/O map</h2>\
<p>The devices this node drives (up to 16, <code>modbus-tcp</code> or <code>enip-io</code>) and the names of their points, in the box's io.map format: <code>device NAME DRIVER IP</code> lines, then <code>in|out NAME bool|int|real DEVICE ADDRESS</code> lines. The program address of each point is listed by <code>GET /api/io_map</code>. Before a map is saved the node asks every device in it, and saves once each has answered; saving restarts the node.</p>\
<form method=\"post\" action=\"/io_map\">\
<label>Map <textarea name=\"map\" rows=\"12\" spellcheck=\"false\">{map}</textarea></label>\
<label>API token <input type=\"password\" name=\"auth\" value=\"\" maxlength=\"64\" autocomplete=\"off\"></label>\
<button type=\"submit\">{map_button}</button>\
</form>\
{check}\
<p>The canvas reads this node at <code>http://{host}:{api_port}/api/</code>; writes need the token as <code>Authorization: Bearer</code>.</p>\
</body></html>",
        name = html_escape(if settings.name.is_empty() {
            "Unnamed node"
        } else {
            &settings.name
        }),
        name_attr = html_escape(&settings.name),
        site = html_escape(&settings.site),
        map = html_escape(map_text),
        refresh = refresh,
        check = check,
        map_button = map_button,
        version = html_escape(view.version),
        board = html_escape(view.board),
        up = view.uptime_ms / 1000,
        heap = heap_text(view),
        link = if view.link_up { "up" } else { "down" },
        ip = view.ip.map_or(String::new(), |ip| format!(", {}", ip_text(ip))),
        module = module,
        notice = notice,
        mode_dhcp = mode_dhcp,
        mode_static = mode_static,
        ip_v = html_escape(&ip),
        prefix = prefix,
        gateway = html_escape(&gateway),
        sink = html_escape(&sink),
        token_state = if settings.token.is_empty() {
            "; none is set, so every write is refused"
        } else {
            ""
        },
        api_port = settings.api_port,
        pages = pages_field(settings),
        host = view.ip.map_or_else(|| String::from("<node>"), ip_text),
    )
}

#[cfg(test)]
pub(crate) fn sample_view() -> NodeView {
    use alloc::vec;
    NodeView {
        module: Some(ModuleView {
            name: "chase".into(),
            scan_ms: 10.0,
            state: State::Running,
            scans: 1234,
            overruns: 2,
            last_overrun_ms_ago: Some(5000),
            timing: Some(Timing {
                window: 1000,
                exec: Spread {
                    min: 100.0,
                    mean: 150.0,
                    max: 400.0,
                    p99: 300.0,
                },
                late: Spread {
                    min: 0.0,
                    mean: 10.0,
                    max: 90.0,
                    p99: 60.0,
                },
            }),
            source: "PROGRAM chase\nEND_PROGRAM\n".into(),
        }),
        signals: vec![
            SignalView {
                name: "di0".into(),
                dir: "in",
                value: Some(SignalValue::Bool(true)),
                quality: "good",
                point_error: None,
                sim: false,
            },
            SignalView {
                name: "do0".into(),
                dir: "out",
                value: Some(SignalValue::Bool(false)),
                quality: "good",
                point_error: None,
                sim: false,
            },
        ],
        devices: vec![DeviceView {
            name: "rio".into(),
            state: "up",
            error: None,
            address: Some("192.168.3.60:502".into()),
        }],
        seq: 42,
        at_ms: 123_456,
        uptime_ms: 600_000,
        clock_offset_ms: None,
        heap_used: 50_000,
        heap_peak: 60_000,
        heap_size: 112 * 1024,
        heap_external: None,
        mac: [0x24, 0x4c, 0xab, 0x03, 0xcf, 0x64],
        ip: Some([10, 0, 0, 50]),
        link_up: true,
        version: "0.1.0",
        board: "ESP32-POE-ISO",
        io_map: "device rio modbus-tcp 192.168.3.60\n".into(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: Some(crate::ota::status::Firmware {
            version: "0.1.0",
            build: "",
            chip: "esp32p4",
            slot: Some(0),
            trial: crate::ota::status::Trial::Confirmed,
            fetch: crate::ota::status::Fetch::Idle,
        }),
        keeps_stop: false,
        stopped: None,
        map_error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn settings() -> Settings {
        Settings {
            name: "press-4".into(),
            site: "line-a".into(),
            token: "tok".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn module_json_has_the_box_fields() {
        let v = sample_view();
        let j = modules(&v);
        let m = &j[0];
        assert_eq!(m["name"], "chase");
        assert_eq!(m["status"]["state"], "running");
        assert_eq!(m["scan_ms"], 10.0);
        assert_eq!(m["stats"]["scans"], 1234);
        assert_eq!(m["stats"]["overruns"], 2);
        assert_eq!(m["stats"]["last_overrun_ms_ago"], 5000);
        assert_eq!(m["timing"]["window"], 1000);
        assert_eq!(m["timing"]["exec_us"]["p99"], 300.0);
        assert_eq!(m["timing"]["late_us"]["max"], 90.0);
        let d = module_detail(v.module.as_ref().unwrap());
        assert_eq!(d["source"], "PROGRAM chase\nEND_PROGRAM\n");
        assert_eq!(d["ports"], json!([]));
        assert!(d["manifest"].is_null());
    }

    #[test]
    fn faulted_and_missing_modules() {
        let mut v = sample_view();
        v.module.as_mut().unwrap().state = State::Faulted("division by zero".into());
        v.module.as_mut().unwrap().timing = None;
        let m = &modules(&v)[0];
        assert_eq!(m["status"]["state"], "faulted");
        assert_eq!(m["status"]["fault"]["text"], "division by zero");
        assert!(m["timing"].is_null());
        v.module = None;
        assert_eq!(modules(&v), json!([]));
    }

    #[test]
    fn values_event_and_signals() {
        let v = sample_view();
        let e = values_event(&v);
        assert_eq!(e["seq"], 42);
        assert_eq!(e["at_ms"], 123_456);
        assert_eq!(e["signals"][0]["name"], "di0");
        assert_eq!(e["signals"][0]["value"], true);
        assert_eq!(e["signals"][0]["quality"], "good");
        assert_eq!(e["signals"][1]["dir"], "out");
        assert_eq!(e["modules"][0]["name"], "chase");
        assert_eq!(e["forces"], json!([]));
    }

    #[test]
    fn devices_site_node_and_io_map() {
        let v = sample_view();
        let d = devices(&v);
        assert_eq!(d[0]["state"], "up");
        assert_eq!(d[0]["address"], "192.168.3.60:502");
        assert!(d[0].get("error").is_none());
        let s = site(&v, &settings());
        assert_eq!(s["site"], "line-a");
        assert_eq!(s["self"]["id"], "244cab03cf64");
        assert_eq!(s["self"]["status"]["running"], 1);
        assert_eq!(s["self"]["status"]["devices"]["up"], 1);
        assert_eq!(s["peers"], json!([]));
        let n = node(&v, &settings());
        assert_eq!(n["mac"], "24:4c:ab:03:cf:64");
        assert_eq!(n["ip"], "10.0.0.50");
        assert_eq!(n["heap"]["peak"], 60_000);
        assert!(n["heap"].get("external").is_none());
        // A board with PSRAM: the second region is its own object, and the
        // page says it too.
        let mut with_psram = v.clone();
        with_psram.heap_external = Some((32 * 1024 * 1024, 4096));
        let n2 = node(&with_psram, &settings());
        assert_eq!(n2["heap"]["external"]["size"], 32 * 1024 * 1024);
        assert_eq!(n2["heap"]["external"]["used"], 4096);
        assert_eq!(n2["heap"]["size"], 112 * 1024);
        assert!(
            settings_page(&with_psram, &settings(), None)
                .contains("4096 of 33554432 bytes of external memory")
        );
        assert!(!settings_page(&v, &settings(), None).contains("external memory"));
        assert_eq!(n["net"]["mode"], "dhcp");
        assert_eq!(io_map(&v)["text"], "device rio modbus-tcp 192.168.3.60\n");
        assert_eq!(io_map(&v)["image"], json!([]), "a map with no points lists none");
        let mut with_points = v.clone();
        with_points.io_map = crate::iomap::tests::THREE.into();
        let image = io_map(&with_points)["image"].clone();
        assert_eq!(
            image[0],
            json!({ "name": "estop", "dir": "I", "address": "%IX0.0" })
        );
        assert_eq!(image.as_array().unwrap().len(), 7);
        let mut broken = v.clone();
        broken.io_map = "not a map".into();
        assert!(io_map(&broken).get("image").is_none());
        let sj = settings_json(&settings());
        assert_eq!(sj["token_set"], true);
        assert!(sj.get("token").is_none());
    }

    #[test]
    fn io_map_lists_what_the_node_shares_and_its_port() {
        let mut v = sample_view();
        let off = io_map(&v);
        assert_eq!(off["shares"], json!([]));
        assert!(off["modbus_port"].is_null(), "no share, no server");
        v.shares = vec![
            ShareView {
                name: "speed".into(),
                ty: "int",
                address: "hr:0".into(),
                writable: false,
                bound: true,
                value: Some(SignalValue::Int(1500)),
            },
            ShareView {
                name: "run_cmd".into(),
                ty: "bool",
                address: "coil:0".into(),
                writable: true,
                bound: false,
                value: Some(SignalValue::Bool(false)),
            },
        ];
        let on = io_map(&v);
        assert_eq!(on["modbus_port"], 502);
        assert_eq!(
            on["shares"][0],
            json!({ "name": "speed", "type": "int", "address": "hr:0", "access": "read", "bound": true, "value": 1500 })
        );
        assert_eq!(on["shares"][1]["access"], "read/write");
        assert_eq!(on["shares"][1]["bound"], false);
        assert_eq!(on["shares"][1]["value"], false);
    }

    #[test]
    fn beacon_is_the_box_format() {
        let b = beacon(&sample_view(), &settings());
        let lines: Vec<&str> = b.lines().collect();
        assert_eq!(
            lines,
            [
                "helmsman-site 1",
                "site line-a",
                "id 244cab03cf64",
                "name press-4",
                "api 8080",
                "version 0.1.0"
            ]
        );
    }

    #[test]
    fn settings_from_a_form() {
        let pairs = vec![
            ("mode".to_string(), "static".to_string()),
            ("ip".into(), "10.0.0.60".into()),
            ("prefix".into(), "24".into()),
            ("gateway".into(), "10.0.0.1".into()),
            ("name".into(), "press-5".into()),
            ("site".into(), "line-a".into()),
            ("token".into(), String::new()),
            ("log_sink".into(), "10.0.0.241:9514".into()),
            ("api_port".into(), "8080".into()),
        ];
        let s = settings_from_pairs(&settings(), &pairs).unwrap();
        assert_eq!(
            s.net,
            Net::Static {
                ip: [10, 0, 0, 60],
                prefix: 24,
                gateway: [10, 0, 0, 1]
            }
        );
        assert_eq!(s.name, "press-5");
        assert_eq!(s.token, "tok", "a blank token keeps the current one");
        assert_eq!(s.log_sink, Some(([10, 0, 0, 241], 9514)));
        let bad = vec![
            ("mode".to_string(), "static".to_string()),
            ("ip".into(), "nope".into()),
        ];
        assert!(settings_from_pairs(&settings(), &bad).is_err());
        let bad_name = vec![("name".to_string(), "has space".to_string())];
        assert!(settings_from_pairs(&settings(), &bad_name).is_err());
    }

    #[test]
    fn settings_from_json() {
        let j = json!({ "net": { "mode": "dhcp" }, "name": "n1", "token": "new", "log_sink": null, "api_port": 8081 });
        let s = settings_from_pairs(&settings(), &settings_pairs_from_json(&j)).unwrap();
        assert_eq!(s.net, Net::Dhcp);
        assert_eq!(s.name, "n1");
        assert_eq!(s.token, "new");
        assert_eq!(s.log_sink, None);
        assert_eq!(s.api_port, 8081);
    }

    #[test]
    fn the_page_escapes_and_never_echoes_the_token() {
        let mut s = settings();
        s.name = "a<b".into();
        s.token = "sup3r".into();
        let page = settings_page(&sample_view(), &s, Some("saved <ok>"));
        assert!(page.contains("a&lt;b"));
        assert!(page.contains("saved &lt;ok&gt;"));
        assert!(!page.contains("sup3r"));
        assert!(page.contains("name=\"mode\" value=\"dhcp\" checked"));
    }
}
