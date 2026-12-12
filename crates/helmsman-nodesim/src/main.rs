//! The stand-in Skipper (card `node-sim`): the P4 node's API and behaviour
//! on loopback, with a control port for tests. Every request goes through
//! `helmsman_nodecore::sequence::Sequence` and the router's reply
//! builders, as on both firmwares; [`runner::Runner`] carries out each
//! `Step` the way the P4's does (node.rs:754-1172), on a two-slot flash
//! ([`flash::Flash`]) judged by reading both slots back. It drives no
//! device.
//!
//! ```text
//! helmsman-nodesim [--listen ADDR] [--control ADDR] [--token T]
//!                  [--io-map FILE] [--program NAME=FILE] [--reboot-ms N]
//! ```
//!
//! The first line on stdout is `{"api":"127.0.0.1:P","control":"127.0.0.1:Q"}`.
//! `HELMSMAN_EXIT_WITH_STDIN=1` ends it when its stdin closes.
//! docs/ARCHITECTURE.md has the map of what follows the firmware where.
//!
//! Where the stand-in is not the firmware:
//! - It keeps listening on `--listen` whatever a saved settings record says
//!   about the address or the API port; a DHCP setting reports no address
//!   (there is no lease), where the P4 waits for its link.
//! - A `half` fault on the save step is not taken by a settings save (the
//!   settings record is one copy, as flash.rs writes it): it stays armed
//!   for the next list or deploy-with-list frame.
//! - A firmware update answers 404, as a board with one app slot does; the
//!   P4 has two slots and fetches the image.
//! - There are no device links. Each device is up unless the control port
//!   says otherwise (a Modbus device with no points stays unknown); a link
//!   follows its answer within a scan tick, so a Stop's zeros are
//!   `answered` or `sent` a tick after they are due. Real inputs stay zero,
//!   the driven outputs go to no device. No Modbus server on 502 (the
//!   share binding still runs), no beacon, no trial.
//! - The scan loop is a host thread on a 10 ms sleep, not the esp-rtos
//!   executor: timing, lateness and overrun counts say nothing about the
//!   board. Hold `step` stands in for the single executor (nothing on the
//!   API port runs during a slow step, and a comms check waits); without
//!   it requests, the check and scans interleave as threads do. A held step does its work only at release,
//!   so a power cycle during the hold leaves it undone.
//! - Any reset ends a hold, a planned one included (the brief says a power
//!   cycle does). A hold asked for while the node restarts is refused
//!   (409), so a reset always completes.
//! - `drop` and `delay` on the save step apply to the list or settings
//!   save request; `refuse`, `refuse_written` and `half` to its frame or
//!   settings write. The deploy step's faults also apply to
//!   `POST /api/deploy`.
//! - The comms check reads uptime, not the clock `POST /clock` moves, and
//!   takes about a millisecond a device; the board dials, waits its turn
//!   after a silent device (dial.rs) and can take seconds.
//! - `helmsman-iec` is the std build here, the `libm` one on the board: a
//!   float function can differ in the last bits.
//! - Heap figures are 0, the board name and MAC are fixed.
//! - A reset is `--reboot-ms` of a closed API port, not a boot (no link
//!   wait). `--io-map` alone seeds one record (the boot's stopped write
//!   adds the second); `--program` seeds two, as the bench seed does.
//! - A fifth connection is accepted and closed unanswered; the board
//!   refuses it. `drop` closes the connection; the board has no such step.
#![forbid(unsafe_code)]

extern crate alloc;

mod api;
mod control;
mod flash;
mod node;
mod runner;

/// The firmware's own glue between a program's ports and the I/O map
/// (crates/helmsman-node-p4/src/bind.rs), compiled here unchanged: it
/// needs only helmsman-iec and helmsman-nodecore, so the stand-in runs the
/// code the node runs. Some of it only the firmware calls.
#[path = "../../helmsman-node-p4/src/bind.rs"]
#[allow(
    dead_code,
    reason = "clear_share_outputs has no caller in the firmware either"
)]
mod bind;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::settings::Settings;

use flash::Flash;
use node::{Boot, Live, Sim};

/// What the command line asked for.
struct Config {
    listen: SocketAddr,
    control: SocketAddr,
    token: String,
    io_map: Option<String>,
    program: Option<(String, String)>,
    reboot_ms: u64,
}

fn refuse(msg: &str) -> ExitCode {
    eprintln!("helmsman-nodesim: {msg}");
    ExitCode::from(2)
}

fn loopback(flag: &str, value: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = value
        .parse()
        .map_err(|_| format!("{flag}: {value:?} is not an address like 127.0.0.1:0"))?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "{flag}: {addr} is not a loopback address; the stand-in listens on loopback only"
        ));
    }
    Ok(addr)
}

fn read_file(flag: &str, path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{flag}: cannot read {path:?}: {e}"))
}

const FLAGS: [&str; 6] = [
    "--listen",
    "--control",
    "--token",
    "--io-map",
    "--program",
    "--reboot-ms",
];

/// Reads the command line. A refusal names the flag, argument or file at
/// fault and never repeats what an unknown flag or a stray argument
/// carried (it may be a token typed in the wrong place).
fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config {
        listen: SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 0),
        control: SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 0),
        token: String::new(),
        io_map: None,
        program: None,
        reboot_ms: 1500,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if !arg.starts_with('-') {
            return Err(String::from(
                "unexpected argument (not shown); every value follows its flag",
            ));
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg.as_str(), None),
        };
        if !FLAGS.contains(&flag) {
            // Only what can be said safely: a known flag it begins with,
            // or the name up to `=`.
            return Err(match FLAGS.iter().find(|f| flag.starts_with(**f)) {
                Some(known) => {
                    format!("unknown flag: it begins with {known} but has more stuck to it (not shown)")
                }
                None if inline.is_some() => format!("unknown flag {flag} (its value is not shown)"),
                None => format!("unknown flag {flag}"),
            });
        }
        if flag == "--token" && inline.is_some() {
            return Err(String::from(
                "--token: give the token as the next argument, not after = (not shown)",
            ));
        }
        let value = match inline {
            Some(v) => v,
            None => it
                .next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))?,
        };
        match flag {
            "--listen" => cfg.listen = loopback(flag, &value)?,
            "--control" => cfg.control = loopback(flag, &value)?,
            "--token" => cfg.token = value,
            "--io-map" => cfg.io_map = Some(read_file(flag, &value)?),
            "--program" => {
                let (name, file) = value
                    .split_once('=')
                    .ok_or_else(|| format!("{flag}: want NAME=FILE, got {value:?}"))?;
                if name.is_empty() {
                    return Err(format!("{flag}: the NAME before = is empty"));
                }
                cfg.program = Some((name.to_string(), read_file(flag, file)?));
            }
            "--reboot-ms" => {
                cfg.reboot_ms = value
                    .parse()
                    .map_err(|_| format!("{flag}: {value:?} is not a number of milliseconds"))?;
            }
            _ => unreachable!("every flag is matched above"),
        }
    }
    Ok(cfg)
}

/// A node that was set up before: the factory settings record with the
/// token the flag gives, and on flash what the flags say. `--program` is
/// that program on two records in a row, both stopped, as the bench seed
/// writes it (node.rs:291-303), beside `--io-map`'s list if there is one;
/// `--io-map` alone is one record of an empty program and that list.
fn build(cfg: &Config) -> Result<Arc<Sim>, String> {
    let mut settings = Settings::factory();
    settings.token.clone_from(&cfg.token);
    settings.api_port = cfg.listen.port();
    if let Err(e) = settings.validate() {
        // `Invalid` names the field and never the value.
        return Err(format!("--token: {e}"));
    }
    let mut flash = Flash::new(settings.clone());
    let map = cfg.io_map.as_deref().unwrap_or("");
    let seeded = match &cfg.program {
        Some((name, source)) => flash
            .write_record(name, source, map, true, || None)
            .and_then(|()| flash.write_record(name, source, map, true, || None))
            .map_err(|e| format!("--program: {e}")),
        None if cfg.io_map.is_some() => flash
            .write_record("", "", map, true, || None)
            .map_err(|e| format!("--io-map: {e}")),
        None => Ok(()),
    };
    seeded?;
    let placeholder = Arc::new(Boot {
        started: Instant::now(),
        alive: AtomicBool::new(false),
        live: Mutex::new(Live::default()),
        exec: Mutex::new(()),
        map: helmsman_nodecore::iomap::IoMap::factory([0; 4], "rio"),
        plans: Vec::new(),
        settings,
        conns: Mutex::new(HashMap::new()),
        advance_ms: AtomicU64::new(0),
        waiting: Mutex::new(None),
        number: 0,
    });
    let sim = Arc::new(Sim {
        reboot_ms: cfg.reboot_ms,
        report_ms: node::REPORT_EVERY_MS,
        flash: Mutex::new(flash),
        faults: Mutex::new(HashMap::new()),
        answers: Mutex::new(HashMap::new()),
        log: Mutex::new(Vec::new()),
        boots: AtomicU64::new(0),
        boot: Mutex::new(placeholder),
        rebooting: AtomicBool::new(false),
        released: Mutex::new(0),
        release_cv: Condvar::new(),
        conn_ids: AtomicU64::new(0),
        hold: Mutex::new(None),
        hold_cv: Condvar::new(),
    });
    let first = node::boot(&sim, Cause::PowerOn);
    *node::lock(&sim.boot) = first;
    Ok(sim)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => return refuse(&e),
    };
    let api_listener = match TcpListener::bind(cfg.listen) {
        Ok(l) => l,
        Err(e) => return refuse(&format!("--listen: cannot bind {}: {e}", cfg.listen)),
    };
    let control_listener = match TcpListener::bind(cfg.control) {
        Ok(l) => l,
        Err(e) => return refuse(&format!("--control: cannot bind {}: {e}", cfg.control)),
    };
    let (Ok(api_at), Ok(control_at)) = (api_listener.local_addr(), control_listener.local_addr()) else {
        return refuse("cannot read the bound addresses");
    };
    let mut cfg = cfg;
    cfg.listen = api_at;
    let sim = match build(&cfg) {
        Ok(s) => s,
        Err(e) => return refuse(&e),
    };

    if std::env::var("HELMSMAN_EXIT_WITH_STDIN").is_ok_and(|v| v == "1") {
        std::thread::spawn(|| {
            let mut sink = [0u8; 256];
            let mut stdin = std::io::stdin();
            while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
            std::process::exit(0);
        });
    }

    let line = serde_json::json!({"api": api_at.to_string(), "control": control_at.to_string()});
    {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    let for_control = Arc::clone(&sim);
    std::thread::spawn(move || control::accept_loop(&for_control, &control_listener, control_at));
    api::accept_loop(&sim, &api_listener);
    ExitCode::SUCCESS
}
