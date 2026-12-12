//! The API port: what `crates/helmsman-node-p4/src/server.rs` does on the
//! node's settings port, over a loopback socket. The parse, the router, the
//! replies, the CORS headers and the event stream are `helmsman-nodecore`'s,
//! the same code the firmware runs. A deploy, a control, a list or settings
//! save is taken by the node's step machine (`Sequence::ask`, in one lock
//! hold) and answered by its ticket, as server.rs:171-563 does; the steps
//! themselves are the scan loop's ([`crate::runner::Runner`]).

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use helmsman_nodecore::api;
use helmsman_nodecore::check::Check;
use helmsman_nodecore::http::{self, Read as HttpRead, Response};
use helmsman_nodecore::ioplan;
use helmsman_nodecore::program::Found;
use helmsman_nodecore::router::{self, Control, Effect, Outcome};
use helmsman_nodecore::runstate::Why;
use helmsman_nodecore::sequence::{Answer, Ask, Refused, Save, Sequence, Ticket};
use helmsman_nodecore::zeros::Took;

use crate::node::{Boot, Job, Live, LogEntry, Mode, Sim, Step, lock, view};

/// Reads from a peer that stall longer than this end the connection
/// (server.rs:34).
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a request waits for its answer (server.rs:35-38).
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a start waits for its first scan (server.rs:39-41).
const FIRST_SCAN: Duration = Duration::from_millis(500);
/// How often the values stream looks for a new publication (server.rs:43).
pub const STREAM_POLL: Duration = Duration::from_millis(100);
/// Connections served at once (server.rs:51).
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

/// One connection (server.rs:95-132).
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
                return finish(boot, &mut stream, &Response::error(431, "request head too long"));
            }
            Err(http::HttpError::BodyTooLong) => {
                return finish(boot, &mut stream, &Response::error(413, "request body too long"));
            }
            Err(http::HttpError::Malformed) => {
                return finish(boot, &mut stream, &Response::error(400, "malformed request"));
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
    boot.turn();
    if !boot.is_alive() {
        return;
    }
    match router::handle(&request, &view(boot), &boot.settings) {
        Outcome::Reply(r) => {
            let segments = request.segments();
            let is_module_read = request.method == "GET"
                && segments.len() == 3
                && segments[..2] == ["api", "modules"]
                && r.status == 200;
            let r = if is_module_read {
                match sim.take_fault_at(Step::Module, |_| true) {
                    Some((Mode::Refuse, _)) => Response::error(404, "no such module on this node"),
                    Some((Mode::Drop, _)) => return,
                    Some((Mode::Delay(ms), since)) => {
                        sim.wait_released(boot, ms, since);
                        r
                    }
                    _ => r,
                }
            } else {
                r
            };
            if !send(boot, &mut stream, &r) {
                return;
            }
            set_status(r.status);
            drain(&mut stream);
        }
        Outcome::Stream => {
            set_status(200);
            events(boot, &mut stream);
        }
        Outcome::Effect(effect) => {
            let Some(reply) = perform(sim, boot, effect) else {
                return;
            };
            if !send(boot, &mut stream, &reply) {
                return;
            }
            set_status(reply.status);
            // A save that restarts the node waits for this reply to leave
            // (the sequence's Flush step); the reset is the scan loop's.
            if restarting(&reply) {
                let _ = stream.flush();
                boot.with(|live| live.flushed = true);
            }
            drain(&mut stream);
        }
    }
}

/// The reply says the node restarts now (server.rs:134-138).
fn restarting(r: &Response) -> bool {
    const SAYS: &[u8] = b"\"restarting\":true";
    r.status == 303 || r.body.windows(SAYS.len()).any(|w| w == SAYS)
}

/// Sends the reply once the executor is free; false when the node went
/// down first (the reply never leaves).
fn send(boot: &Boot, stream: &mut TcpStream, r: &Response) -> bool {
    boot.turn();
    if !boot.is_alive() {
        return false;
    }
    stream.write_all(&r.encode()).is_ok()
}

/// Ends the connection; the peer's unread bytes are drained for a moment
/// first, so closing does not reset the reply away.
fn drain(stream: &mut TcpStream) {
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

fn finish(boot: &Boot, stream: &mut TcpStream, r: &Response) {
    if send(boot, stream, r) {
        drain(stream);
    }
}

/// The values stream (server.rs:144-169).
fn events(boot: &Boot, stream: &mut TcpStream) {
    if stream.write_all(&http::sse_head()).is_err() {
        return;
    }
    let mut last = None;
    loop {
        boot.turn();
        if !boot.is_alive() {
            return;
        }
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

/// server.rs:171-175.
fn take(boot: &Boot, ask: Ask, job: Option<Job>) -> Result<Ticket, Refused> {
    take_seen(boot, ask, job).map(|(t, ..)| t)
}

/// server.rs:177-182.
fn take_seen(boot: &Boot, ask: Ask, job: Option<Job>) -> Result<(Ticket, bool, bool), Refused> {
    let now = boot.node_ms();
    boot.with(|live| take_locked(live, ask, job, now))
}

/// server.rs:184-196.
fn take_list(boot: &Boot, job: Job) -> Option<Result<Ticket, Refused>> {
    let now = boot.node_ms();
    boot.with(|live| {
        if live.diverged {
            return None;
        }
        live.list_refused = false;
        Some(take_locked(live, Ask::Save(Save::Map), Some(job), now).map(|(t, ..)| t))
    })
}

/// server.rs:198-215.
fn take_locked(
    live: &mut Live,
    ask: Ask,
    job: Option<Job>,
    now: u64,
) -> Result<(Ticket, bool, bool), Refused> {
    let steps = live.steps.as_mut().ok_or(Refused::Busy)?;
    let running = steps.scans();
    let loaded = live.module.state.is_some();
    let t = steps.ask(ask, now)?;
    if let Some(job) = job {
        live.jobs.clear();
        live.jobs.push((t, job));
    }
    live.flushed = false;
    Ok((t, running, loaded))
}

/// Waits for `ticket`'s answer, up to [`APPLY_TIMEOUT`] of real time, the
/// clock read before the answer each time; a start's answer is read again
/// after the program's first scan (server.rs:217-245).
fn answer(boot: &Boot, ticket: Ticket) -> Option<Answer> {
    let start = Instant::now();
    while start.elapsed() < APPLY_TIMEOUT {
        if !boot.is_alive() {
            return None;
        }
        let got = boot.with(|live| {
            live.steps
                .as_ref()
                .and_then(|s| s.answer(ticket))
                .map(|a| (a, live.module.scans))
        });
        if let Some((a, scans)) = got {
            if let Answer::Running { .. } = a {
                let first = Instant::now();
                while first.elapsed() < FIRST_SCAN && boot.with(|live| live.module.scans) == scans {
                    std::thread::sleep(Duration::from_millis(5));
                    boot.turn();
                }
                return boot.with(|live| live.steps.as_ref().and_then(|s| s.answer(ticket)));
            }
            return Some(a);
        }
        std::thread::sleep(Duration::from_millis(10));
        boot.turn();
    }
    None
}

/// A read of the flash store by a request (server.rs:326, 347, 441): it
/// waits while the store is held; `None` when the node went down first.
fn store_read<R>(sim: &Sim, boot: &Boot, f: impl FnOnce(&crate::flash::Flash) -> R) -> Option<R> {
    if !sim.wait_store_free(boot) {
        return None;
    }
    Some(f(&lock(&sim.flash)))
}

/// Carries an effect out (server.rs:247-318); the reply, or `None` for a
/// request the test tool drops (closed unanswered, not carried out) or one
/// the node went down under.
fn perform(sim: &Arc<Sim>, boot: &Arc<Boot>, effect: Effect) -> Option<Response> {
    let fault = match &effect {
        Effect::Deploy { .. } | Effect::DeployMap { .. } => sim.take_fault_at(Step::Deploy, |_| true),
        Effect::Control { .. } => sim.take_fault_at(Step::Control, |_| true),
        Effect::CheckIoMap { .. } => sim.take_fault_at(Step::Check, |_| true),
        // A save's refusals go to its write (the runner); the request
        // takes only a drop or a delay.
        Effect::SaveIoMap { .. } | Effect::SaveSettings { .. } => {
            sim.take_fault_at(Step::Save, |m| matches!(m, Mode::Drop | Mode::Delay(_)))
        }
        _ => None,
    };
    let delay = match fault {
        Some((Mode::Drop, _)) => return None,
        Some((Mode::Refuse, _)) => return Some(router::check_not_started("a check is already running")),
        Some((Mode::Delay(ms), since)) => Some((ms, since)),
        _ => None,
    };
    let reply = match effect {
        Effect::Deploy { name, source } => deploy(boot, &name, source),
        Effect::DeployMap { name, source, io_map } => deploy_map(sim, boot, &name, &source, &io_map)?,
        Effect::Control { name, action } => control(boot, &name, action),
        Effect::SaveSettings { settings, page } => {
            let t = match take(boot, Ask::Save(Save::Other), Some(Job::Settings(settings))) {
                Ok(t) => t,
                Err(r) if page => {
                    return Some(router::settings_not_saved(
                        page,
                        &view(boot),
                        &boot.settings,
                        router::refusal(r).1,
                    ));
                }
                Err(r) => return Some(router::refused(r)),
            };
            match answer(boot, t) {
                Some(Answer::Restarting) => router::settings_saved(page, true),
                Some(Answer::NotSaved { .. }) => router::settings_not_saved(
                    page,
                    &view(boot),
                    &boot.settings,
                    if unreadable(boot) {
                        UNREADABLE_SETTINGS
                    } else {
                        "the settings could not be written to flash; nothing was changed and the program is stopped"
                    },
                ),
                _ => router::not_finished("settings save"),
            }
        }
        Effect::FirmwareFetch { .. } | Effect::FirmwareConfirm => {
            Response::error(404, "this board cannot update its firmware over the network")
        }
        Effect::CheckIoMap { text, page } => {
            let started = helmsman_nodecore::iomap::parse(&text).is_ok_and(|map| {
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
                router::check_started(page)
            } else {
                router::check_not_started("a check is already running")
            }
        }
        Effect::SetSim { point, value } => {
            boot.with(|live| ioplan::put_at(&mut live.inputs, &point, value));
            router::sim_set(&point.name, value)
        }
        Effect::SetTime { unix_ms } => {
            let up = boot.uptime_ms();
            boot.with(|live| live.clock_offset_ms = Some(unix_ms.saturating_sub(up)));
            router::time_set(unix_ms)
        }
        Effect::SaveIoMap { text, page } => save_io_map(sim, boot, &text, page)?,
    };
    if let Some((ms, since)) = delay {
        sim.wait_released(boot, ms, since);
    }
    boot.is_alive().then_some(reply)
}

/// server.rs:320-367.
fn save_io_map(sim: &Sim, boot: &Boot, text: &str, page: bool) -> Option<Response> {
    let Some(taken) = take_list(boot, Job::Map(text.to_string())) else {
        let bad = store_read(sim, boot, |f| matches!(f.found(), Found::Bad))?;
        let why = if bad { UNREADABLE_LIST } else { DIVERGED_LIST };
        return Some(router::io_map_not_saved(page, &view(boot), &boot.settings, why));
    };
    let t = match taken {
        Ok(t) => t,
        Err(r) if page => {
            return Some(router::io_map_not_saved(
                page,
                &view(boot),
                &boot.settings,
                router::refusal(r).1,
            ));
        }
        Err(r) => return Some(router::refused(r)),
    };
    Some(match answer(boot, t) {
        Some(Answer::Restarting) => router::io_map_saved(page, true),
        Some(Answer::NotSaved { .. }) => {
            let landed = store_read(sim, boot, |f| f.program().is_some_and(|p| p.map == text))?;
            let refused = boot.with(|live| std::mem::take(&mut live.list_refused));
            let why = if refused {
                DIVERGED_LIST_STOPPED
            } else if landed {
                LIST_LANDED
            } else if unreadable(boot) {
                UNREADABLE_LIST
            } else {
                "the list could not be written to flash; nothing was changed and the program is stopped"
            };
            router::io_map_not_saved(page, &view(boot), &boot.settings, why)
        }
        _ => router::not_finished("list save"),
    })
}

/// server.rs:384-416.
fn deploy(boot: &Boot, name: &str, source: String) -> Response {
    let bytes = source.len();
    let (t, was_running, was_loaded) = match take_seen(
        boot,
        Ask::Deploy,
        Some(Job::Deploy {
            name: name.to_string(),
            source,
        }),
    ) {
        Ok(t) => t,
        Err(r) => return router::refused(r),
    };
    let got = answer(boot, t);
    if got.is_none() {
        let _ = take_errors(boot, t);
    }
    match got {
        Some(Answer::Running { kept: true }) => router::deployed(name, bytes),
        Some(Answer::Running { kept: false }) => router::deployed_not_kept(
            name,
            "too big to keep on flash: it runs until the node restarts, then the program before it is loaded, stopped",
        ),
        Some(Answer::Faulted) => router::faulted_at_start(name, "deploy"),
        Some(Answer::DeployRefused) => refusal_reply(boot, t, was_running, was_loaded),
        Some(Answer::NotSaved { stopped_saved }) => {
            router::start_not_saved(name, Control::Restart, stopped_saved)
        }
        Some(Answer::Cancelled | Answer::Stopped { .. }) => router::cancelled("deploy"),
        _ => router::not_finished("deploy"),
    }
}

/// server.rs:418-454.
fn deploy_map(sim: &Sim, boot: &Boot, name: &str, source: &str, io_map: &str) -> Option<Response> {
    let (t, was_running, was_loaded) = match take_seen(
        boot,
        Ask::DeployMap,
        Some(Job::DeployMap {
            name: name.to_string(),
            source: source.to_string(),
            map: io_map.to_string(),
        }),
    ) {
        Ok(t) => t,
        Err(r) => return Some(router::refused(r)),
    };
    let got = answer(boot, t);
    if got.is_none() {
        let _ = take_errors(boot, t);
    }
    Some(match got {
        Some(Answer::Restarting) => router::deployed_on_map(name, io_map),
        Some(Answer::DeployRefused) => refusal_reply(boot, t, was_running, was_loaded),
        Some(Answer::NotSaved { .. }) => {
            let landed = store_read(sim, boot, |f| {
                f.program()
                    .is_some_and(|p| p.name == name && p.source == source && p.map == io_map)
            })?;
            if landed {
                Response::error(500, DEPLOY_MAP_LANDED)
            } else {
                router::deploy_on_map_not_saved()
            }
        }
        Some(Answer::Cancelled) => router::cancelled("deploy"),
        _ => router::not_finished("deploy"),
    })
}

/// server.rs:456-477.
fn refusal_reply(boot: &Boot, t: Ticket, was_running: bool, was_loaded: bool) -> Response {
    let errors = take_errors(boot, t);
    let (name, running, unloaded) = boot.with(|live| {
        let steps = live.steps.as_ref();
        (
            live.module.name.clone(),
            steps.is_some_and(Sequence::scans),
            steps
                .and_then(Sequence::stopped)
                .is_some_and(|s| s.why == Why::NotLoaded),
        )
    });
    if unloaded && was_loaded {
        return router::deploy_refused_unloaded(&errors);
    }
    if !was_running {
        return router::deploy_refused(&errors);
    }
    router::deploy_refused_after(&name, &errors, if running { "running" } else { "stopped" })
}

/// server.rs:479-486.
fn unreadable(boot: &Boot) -> bool {
    boot.with(|live| live.steps.as_ref().is_some_and(Sequence::unreadable))
}

// server.rs:488-493, the firmware's texts.
const DEPLOY_MAP_LANDED: &str = "the node could not confirm that the program and the list were written to flash, but they are there now; it did not restart onto them. The program that was loaded before, if any, is loaded again, stopped, and the new program and list load at the node's next restart. A program deployed before then is stored with the list the node runs on now, which replaces them";
const LIST_LANDED: &str = "the node could not confirm that the list was written to flash, but it is there now; it did not restart onto it. The program is stopped, on the list it had until the node restarts, and the new list loads at the next restart. A program deployed before then is stored with the list the node runs on now, which replaces the new one";
const DIVERGED_LIST: &str = "the list was not saved and nothing was changed: what is stored on this node differs from what it runs, since an earlier save could not be confirmed. Restart the node to load what is stored, then save the list again";
const DIVERGED_LIST_STOPPED: &str = "the list was not saved and the program is stopped: what is stored on this node differs from what it runs, since an earlier save could not be confirmed. Restart the node to load what is stored, then save the list again";
const UNREADABLE_SETTINGS: &str = "the program stored on this node cannot be read, so the settings were not saved and nothing was changed. Deploy a program to repair the store, then save the settings again";
const UNREADABLE_LIST: &str = "the program stored on this node cannot be read, so the list was not saved and nothing was changed. Deploy a program with this list to repair the store";

/// server.rs:495-500.
fn take_errors(boot: &Boot, t: Ticket) -> Vec<String> {
    boot.with(|live| {
        let at = live.refused.iter().position(|(k, _)| *k == t);
        at.map(|k| live.refused.swap_remove(k).1).unwrap_or_default()
    })
}

/// server.rs:502-522.
fn control(boot: &Boot, name: &str, action: Control) -> Response {
    if action == Control::Stop {
        return stop(boot);
    }
    let ask = if action == Control::Run {
        Ask::Run
    } else {
        Ask::Restart
    };
    let t = match take(boot, ask, None) {
        Ok(t) => t,
        Err(r) => return router::refused(r),
    };
    match answer(boot, t) {
        Some(Answer::Running { .. }) => router::controlled(name, action, "running"),
        Some(Answer::Faulted) => router::faulted_at_start(name, action.name()),
        Some(Answer::NotSaved { stopped_saved }) => router::start_not_saved(name, action, stopped_saved),
        Some(Answer::Cancelled) => router::cancelled(action.name()),
        _ => router::not_finished(action.name()),
    }
}

/// A Stop: taken always; the outputs zeroed in the same lock hold as the
/// request is taken, and the program it stops named there
/// (server.rs:524-563).
fn stop(boot: &Boot) -> Response {
    let now = boot.node_ms();
    let t = boot.with(|live| {
        let name = live.module.state.as_ref().map(|_| live.module.name.clone());
        let t = live.steps.as_mut().and_then(|s| s.ask(Ask::Stop, now).ok());
        if t.is_some() && live.module.state == Some(api::State::Running) {
            live.module.state = Some(api::State::Stopped);
        }
        live.out.zero();
        live.zeros.begin(now);
        if let Some(t) = t {
            live.stop_names.push((t, name));
        }
        t
    });
    let Some(t) = t else {
        return Response::error(500, "the node is not ready to take requests yet");
    };
    let got = answer(boot, t);
    let (name, devices) = boot.with(|live| {
        let at = live.stop_names.iter().position(|(k, _)| *k == t);
        let name = at.and_then(|k| live.stop_names.swap_remove(k).1);
        let report = live.zeros.report();
        let devices: Vec<(String, Took)> = live.devices.iter().map(|d| d.name.clone()).zip(report).collect();
        (name, devices)
    });
    let Some(name) = name else {
        return router::nothing_to_stop();
    };
    let outputs: Vec<(&str, Took)> = devices.iter().map(|(d, t)| (d.as_str(), *t)).collect();
    match got {
        Some(Answer::Stopped { saved }) => router::stopped(&name, saved, &outputs),
        _ => router::stop_pending(&name),
    }
}
