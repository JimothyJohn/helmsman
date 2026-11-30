//! The API port: what `crates/helmsman-node-p4/src/server.rs` does on the
//! node's settings port, over a loopback socket. The parse, the router, the
//! replies, the CORS headers and the event stream are `helmsman-nodecore`'s,
//! the same code the firmware runs; the effects are carried out here as
//! server.rs:160-239 carries them out.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use helmsman_nodecore::api;
use helmsman_nodecore::check::Check;
use helmsman_nodecore::http::{self, Read as HttpRead, Response};
use helmsman_nodecore::iomap;
use helmsman_nodecore::ioplan;
use helmsman_nodecore::router::{self, Control, Effect, Outcome};

use crate::node::{APPLY_TIMEOUT, Boot, LogEntry, Mode, Pending, Sim, Step, lock, view};

/// Reads from a peer that stall longer than this end the connection
/// (server.rs:33).
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the values stream looks for a new publication (server.rs:37).
pub const STREAM_POLL: Duration = Duration::from_millis(100);
/// Connections served at once (server.rs:45).
pub const CONNECTIONS: usize = 4;

/// Accepts for the life of the process. A connection while the node is
/// resetting, or past the fourth, is closed without a reply (a SYN to a
/// board with no free task is refused; the nearest a bound port comes).
pub fn accept_loop(sim: &Arc<Sim>, listener: &TcpListener) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if sim.rebooting.load(Ordering::SeqCst) {
            continue;
        }
        let boot = sim.current();
        if !boot.is_alive() {
            continue;
        }
        let Ok(held) = stream.try_clone() else { continue };
        let id = sim.conn_ids.fetch_add(1, Ordering::SeqCst);
        {
            let mut conns = lock(&boot.conns);
            if conns.len() >= CONNECTIONS {
                continue;
            }
            conns.insert(id, held);
        }
        // A reset between the check and the insert: end it now.
        if !boot.is_alive() {
            if let Some(s) = lock(&boot.conns).remove(&id) {
                let _ = s.shutdown(Shutdown::Both);
            }
            continue;
        }
        let sim = Arc::clone(sim);
        std::thread::spawn(move || {
            serve(&sim, &boot, stream);
            lock(&boot.conns).remove(&id);
        });
    }
}

fn serve(sim: &Arc<Sim>, boot: &Arc<Boot>, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    let request = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
        match http::parse(&buf) {
            Ok(HttpRead::Done(req, _)) => break req,
            Ok(HttpRead::Incomplete) => {}
            Err(http::HttpError::HeadTooLong) => {
                return finish(&mut stream, &Response::error(431, "request head too long"));
            }
            Err(http::HttpError::BodyTooLong) => {
                return finish(&mut stream, &Response::error(413, "request body too long"));
            }
            Err(http::HttpError::Malformed) => {
                return finish(&mut stream, &Response::error(400, "malformed request"));
            }
        }
    };
    let idx = {
        let mut log = lock(&sim.log);
        log.push(LogEntry {
            method: request.method.clone(),
            path: request.path.clone(),
            status: None,
        });
        log.len() - 1
    };
    let set_status = |status: u16| {
        if let Some(e) = lock(&sim.log).get_mut(idx) {
            e.status = Some(status);
        }
    };
    let outcome = router::handle(&request, &view(boot), &boot.settings);
    match outcome {
        Outcome::Reply(r) => {
            let is_module_read = request.method == "GET"
                && request.segments().as_slice().first() == Some(&"api")
                && request.segments().get(1) == Some(&"modules")
                && request.segments().len() == 3
                && r.status == 200;
            if is_module_read {
                let mode = sim.take_fault(Step::Module);
                let r = match mode {
                    Some(Mode::Refuse) => Response::error(404, "no such module on this node"),
                    Some(Mode::Drop) => return,
                    Some(Mode::Delay(ms)) => {
                        sim.wait_released(boot, ms);
                        r
                    }
                    None => r,
                };
                if !boot.is_alive() {
                    return;
                }
                set_status(r.status);
                finish(&mut stream, &r);
            } else {
                set_status(r.status);
                finish(&mut stream, &r);
            }
        }
        Outcome::Stream => {
            set_status(200);
            events(boot, &mut stream);
        }
        Outcome::Effect(effect) => {
            let Some((reply, reboot)) = perform(sim, boot, effect) else {
                return;
            };
            if !boot.is_alive() {
                return;
            }
            set_status(reply.status);
            finish(&mut stream, &reply);
            if reboot && boot.is_alive() {
                // server.rs:117-122: flush, wait, reset.
                std::thread::sleep(Duration::from_millis(300));
                if boot.is_alive() {
                    sim.reboot();
                }
            }
        }
    }
}

/// Sends the reply and ends the connection. The peer's unread bytes are
/// drained for a moment first, so closing does not reset the reply away.
fn finish(stream: &mut TcpStream, r: &Response) {
    let _ = stream.write_all(&r.encode());
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let until = Instant::now() + Duration::from_millis(300);
    let mut sink = [0u8; 512];
    while Instant::now() < until {
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

/// The values stream (server.rs:133-156): a `values` event whenever the
/// publication count moves, until the peer goes away.
fn events(boot: &Boot, stream: &mut TcpStream) {
    if stream.write_all(&http::sse_head()).is_err() {
        return;
    }
    let mut last = None;
    while boot.is_alive() {
        let v = view(boot);
        if last != Some(v.seq) {
            last = Some(v.seq);
            let event = http::sse_event("values", &api::values_event(&v));
            if stream.write_all(&event).is_err() || stream.flush().is_err() {
                return;
            }
        }
        std::thread::sleep(STREAM_POLL);
    }
}

/// Waits for the scan loop to clear the pending slot (server.rs:305-314).
fn wait_applied(boot: &Boot) -> bool {
    let start = Instant::now();
    while start.elapsed() < APPLY_TIMEOUT {
        if !boot.is_alive() {
            return false;
        }
        let idle = {
            let _applying = lock(&boot.applying);
            boot.with(|live| live.pending.is_none())
        };
        if idle {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Carries an effect out (server.rs:160-239); the reply, and whether the
/// node restarts after sending it. `None`: the request is dropped without
/// a reply.
#[allow(clippy::too_many_lines)]
fn perform(sim: &Arc<Sim>, boot: &Arc<Boot>, effect: Effect) -> Option<(Response, bool)> {
    let step = match &effect {
        Effect::Deploy { .. } => Some(Step::Deploy),
        Effect::Control { .. } => Some(Step::Control),
        Effect::CheckIoMap { .. } => Some(Step::Check),
        Effect::SaveIoMap { .. } => Some(Step::Save),
        _ => None,
    };
    let mut delay = None;
    if let Some(step) = step {
        match sim.take_fault(step) {
            Some(Mode::Drop) => return None,
            Some(Mode::Refuse) => return Some((refusal(step, &effect, boot), false)),
            Some(Mode::Delay(ms)) => delay = Some(ms),
            None => {}
        }
    }
    let done = match effect {
        Effect::Deploy { name, source } => (deploy(sim, boot, &name, &source), false),
        Effect::Control { name, action } => (control(boot, &name, action), false),
        Effect::SaveSettings { page, .. } => (
            // The settings record is the factory one and stays so: a save
            // that took would move this node's address and token.
            router::settings_not_saved(
                page,
                &view(boot),
                &boot.settings,
                "this stand-in's settings are fixed",
            ),
            false,
        ),
        Effect::FirmwareFetch { .. } | Effect::FirmwareConfirm => (
            Response::error(404, "this board cannot update its firmware over the network"),
            false,
        ),
        Effect::CheckIoMap { text, page } => {
            let started = iomap::parse(&text).is_ok_and(|map| {
                boot.with(|live| {
                    if live.check.running {
                        false
                    } else {
                        live.check = Check::begin(&map);
                        true
                    }
                })
            });
            if started {
                let (sim, boot) = (Arc::clone(sim), Arc::clone(boot));
                std::thread::spawn(move || crate::node::run_check(&sim, &boot));
                (router::check_started(page), false)
            } else {
                (router::check_not_started("a check is already running"), false)
            }
        }
        Effect::SetSim { point, value } => {
            boot.with(|live| ioplan::put_at(&mut live.inputs, &point, value));
            (router::sim_set(&point.name, value), false)
        }
        Effect::SetTime { unix_ms } => {
            let up = boot.uptime_ms();
            boot.with(|live| live.clock_offset_ms = Some(unix_ms.saturating_sub(up)));
            (router::time_set(unix_ms), false)
        }
        Effect::SaveIoMap { text, page } => {
            if !boot.is_alive() {
                return None;
            }
            let written = lock(&sim.store).write_map(&text).map_err(|e| e.to_string());
            match written {
                Ok(()) => (router::io_map_saved(page, true), true),
                Err(why) => (
                    router::io_map_not_saved(page, &view(boot), &boot.settings, &why),
                    false,
                ),
            }
        }
    };
    if let Some(ms) = delay {
        sim.wait_released(boot, ms);
    }
    Some(done)
}

/// What a refused step answers: the firmware's own text where the firmware
/// has the refusal (server.rs:270, 298, 203; flash.rs:39) and the router's
/// for a module that is not there (router.rs:178).
fn refusal(step: Step, effect: &Effect, boot: &Boot) -> Response {
    match step {
        Step::Deploy => Response::error(503, "the scan loop did not take the program in time"),
        Step::Control => Response::error(503, "the scan loop did not take the control in time"),
        Step::Check => router::check_not_started("a check is already running"),
        Step::Save => {
            let page = matches!(effect, Effect::SaveIoMap { page: true, .. });
            router::io_map_not_saved(page, &view(boot), &boot.settings, "the flash driver failed")
        }
        Step::Module => Response::error(404, "no such module on this node"),
    }
}

/// server.rs:260-290.
fn deploy(sim: &Sim, boot: &Boot, name: &str, source: &str) -> Response {
    let bytes = source.len();
    boot.with(|live| {
        live.deployed = None;
        live.pending = Some(Pending::Deploy {
            name: name.to_string(),
            source: source.to_string(),
        });
    });
    if !wait_applied(boot) {
        return Response::error(503, "the scan loop did not take the program in time");
    }
    match boot.with(|live| live.deployed.take()) {
        Some(Ok(())) => {}
        Some(Err(errors)) => return router::deploy_refused(&errors),
        None => return Response::error(500, "the scan loop reported nothing"),
    }
    let kept = if boot.is_alive() {
        lock(&sim.store)
            .write_program(name, source)
            .map_err(|e| e.to_string())
    } else {
        Err(String::from("the node was reset"))
    };
    match kept {
        Ok(()) => router::deployed(name, bytes),
        Err(why) => router::deployed_not_kept(name, &why),
    }
}

/// server.rs:292-302.
fn control(boot: &Boot, name: &str, action: Control) -> Response {
    boot.with(|live| {
        live.controlled = None;
        live.pending = Some(Pending::Control(action));
    });
    if !wait_applied(boot) {
        return Response::error(503, "the scan loop did not take the control in time");
    }
    let state = boot.with(|live| live.controlled.unwrap_or("unknown"));
    router::controlled(name, action, state)
}
