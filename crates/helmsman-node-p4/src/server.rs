//! The HTTP server: [`CONNECTIONS`] at a time on the API port (each open
//! canvas holds one for its values stream), each request read whole, routed by
//! helmsman-nodecore's router against the live state, and the router's
//! effects carried out here: a deploy, a control, a list or settings
//! save and a firmware update are taken by the node's step machine
//! ([`helmsman_nodecore::sequence`], which the scan loop drives) and
//! answered by their ticket; the rest are done here.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::Write;
use helmsman_iec::ImageSizes;
use helmsman_nodecore::api;
use helmsman_nodecore::http::{self, Read as HttpRead, Response};
use helmsman_nodecore::ota::request::Fetch as FetchRequest;
use helmsman_nodecore::ota::status;
use helmsman_nodecore::router::{self, Control, Effect, Outcome};
use helmsman_nodecore::sequence::{Answer, Ask, Refused, Save, Ticket};
use helmsman_nodecore::settings::Settings;

use crate::flash::Store;
use crate::ota;
use crate::state::{self, Job, Shared};

/// Reads from a peer that stall longer than this end the connection.
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a request waits for its answer before it says the result is
/// not known yet: a Stop's zeros take up to half a second and a flash
/// write a few hundred ms more.
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a start waits for its first scan, so a program that faults at
/// once is not answered as running (U13).
const FIRST_SCAN: Duration = Duration::from_millis(500);
/// How often the values stream looks for a new publication.
pub const STREAM_POLL: Duration = Duration::from_millis(100);

/// Connections the API port serves at once. Each open canvas page holds
/// one for its values stream; with two, a second page left no room for
/// the first page's reads, which the node reset (2026-11-24, the drive
/// bench). Four leave two pages watching and room for their reads; each
/// costs about 4 KiB of heap and 2 KiB of the main stack (its task in
/// `.bss`), and six left 37 KiB of stack against 46 KiB with two.
pub const CONNECTIONS: usize = 4;

/// The flash store, shared by the server connections and the boot.
pub type StoreCell = Mutex<CriticalSectionRawMutex, RefCell<Option<Store>>>;

/// What every connection needs.
pub struct Ctx {
    pub shared: &'static Shared,
    pub settings: &'static Settings,
    pub store: &'static StoreCell,
    pub mac: [u8; 6],
    pub board: &'static str,
    pub heap_size: usize,
    pub scan_ms: f64,
    pub sizes: ImageSizes,
    /// The map's shares, to name the values of the write log.
    pub shares: &'static [helmsman_nodecore::iomap::Share],
}

impl Ctx {
    fn view(&self) -> api::NodeView {
        state::view(self.shared, self.mac, self.board, self.heap_size, self.scan_ms)
    }
}

/// Serves connections on the API port for the life of the node;
/// [`CONNECTIONS`] run.
#[embassy_executor::task(pool_size = CONNECTIONS)]
pub async fn http_task(stack: Stack<'static>, ctx: &'static Ctx) -> ! {
    let mut rx = vec![0u8; 2048];
    let mut tx = vec![0u8; 2048];
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_timeout(Some(Duration::from_secs(30)));
    loop {
        if socket.accept(ctx.settings.api_port).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            socket.abort();
            continue;
        }
        // Who is asking, read once while the connection stands (a reset
        // takes the address from the socket): the write log names it.
        let peer = match socket.remote_endpoint().map(|e| e.addr) {
            Some(embassy_net::IpAddress::Ipv4(a)) => Some(a.octets()),
            _ => None,
        };
        serve(&mut socket, ctx, peer).await;
        socket.close();
        let _ = with_timeout(Duration::from_millis(500), socket.flush()).await;
        socket.abort();
    }
}

async fn serve(socket: &mut TcpSocket<'_>, ctx: &Ctx, peer: Option<[u8; 4]>) {
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    let request = loop {
        match with_timeout(READ_TIMEOUT, socket.read(&mut chunk)).await {
            Ok(Ok(0) | Err(_)) | Err(_) => return,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
        }
        match http::parse(&buf) {
            Ok(HttpRead::Done(req, _)) => break req,
            Ok(HttpRead::Incomplete) => {}
            Err(http::HttpError::HeadTooLong) => {
                return send(socket, &Response::error(431, "request head too long")).await;
            }
            Err(http::HttpError::BodyTooLong) => {
                return send(socket, &Response::error(413, "request body too long")).await;
            }
            Err(http::HttpError::Malformed) => {
                return send(socket, &Response::error(400, "malformed request")).await;
            }
        }
    };
    match router::handle(&request, &ctx.view(), ctx.settings) {
        Outcome::Reply(r) => send(socket, &r).await,
        Outcome::Stream => stream(socket, ctx).await,
        Outcome::Effect(effect) => {
            let reply = perform(effect, ctx, peer).await;
            send(socket, &reply).await;
            // A save that restarts the node waits for this reply to leave
            // (the sequence's Flush step); the reset itself is the scan
            // loop's, after flash says stopped.
            if restarting(&reply) {
                let _ = with_timeout(Duration::from_millis(500), socket.flush()).await;
                state::with(ctx.shared, |live| live.flushed = true);
            }
        }
    }
}

/// The reply says the node restarts now (a save, a deploy on a new list).
fn restarting(r: &Response) -> bool {
    const SAYS: &[u8] = b"\"restarting\":true";
    r.status == 303 || r.body.windows(SAYS.len()).any(|w| w == SAYS)
}

async fn send(socket: &mut TcpSocket<'_>, r: &Response) {
    let _ = with_timeout(READ_TIMEOUT, socket.write_all(&r.encode())).await;
}

/// The values stream: a `values` event whenever the publication count
/// moves, until the peer goes away (a write then fails).
async fn stream(socket: &mut TcpSocket<'_>, ctx: &Ctx) {
    if with_timeout(READ_TIMEOUT, socket.write_all(&http::sse_head()))
        .await
        .is_err()
    {
        return;
    }
    let mut last = None;
    loop {
        let view = ctx.view();
        if last != Some(view.seq) {
            last = Some(view.seq);
            let event = http::sse_event("values", &api::values_event(&view));
            match with_timeout(READ_TIMEOUT, socket.write_all(&event)).await {
                Ok(Ok(())) => {}
                _ => return,
            }
            if with_timeout(READ_TIMEOUT, socket.flush()).await.is_err() {
                return;
            }
        }
        Timer::after(STREAM_POLL).await;
    }
}

/// Hands a request to the step machine with what it carries; wakes the
/// scan loop to carry it out.
fn take(ctx: &Ctx, ask: Ask, job: Option<Job>) -> Result<Ticket, Refused> {
    take_seen(ctx, ask, job).map(|(t, ..)| t)
}

/// [`take`], and whether a program was running, and whether one was
/// loaded, when the request was taken (read in the same lock hold).
fn take_seen(ctx: &Ctx, ask: Ask, job: Option<Job>) -> Result<(Ticket, bool, bool), Refused> {
    let now = embassy_time::Instant::now().as_millis();
    state::with(ctx.shared, |live| take_locked(live, ask, job, now))
}

fn take_locked(
    live: &mut state::Live,
    ask: Ask,
    job: Option<Job>,
    now: u64,
) -> Result<(Ticket, bool, bool), Refused> {
    let steps = live.steps.as_mut().ok_or(Refused::Busy)?;
    let running = steps.scans();
    let loaded = live.module.state.is_some();
    let t = steps.ask(ask, now)?;
    if let Some(job) = job {
        // One request at a time is under way: what came before is done.
        live.jobs.clear();
        live.jobs.push((t, job));
    }
    live.flushed = false;
    Ok((t, running, loaded))
}

/// Waits for `ticket`'s answer, up to [`APPLY_TIMEOUT`]. A start's answer
/// is read again after the program's first scan.
async fn answer(ctx: &Ctx, ticket: Ticket) -> Option<Answer> {
    let start = embassy_time::Instant::now();
    while start.elapsed() < APPLY_TIMEOUT {
        let got = state::with(ctx.shared, |live| {
            live.steps
                .as_ref()
                .and_then(|s| s.answer(ticket))
                .map(|a| (a, live.module.scans))
        });
        if let Some((a, scans)) = got {
            if let Answer::Running { .. } = a {
                let first = embassy_time::Instant::now();
                while first.elapsed() < FIRST_SCAN
                    && state::with(ctx.shared, |live| live.module.scans) == scans
                {
                    Timer::after(Duration::from_millis(5)).await;
                }
                return state::with(ctx.shared, |live| {
                    live.steps.as_ref().and_then(|s| s.answer(ticket))
                });
            }
            return Some(a);
        }
        Timer::after(Duration::from_millis(10)).await;
    }
    None
}

/// Carries an effect out; the reply.
async fn perform(effect: Effect, ctx: &Ctx, peer: Option<[u8; 4]>) -> Response {
    match effect {
        Effect::Deploy { name, source } => deploy(name, source, ctx).await,
        Effect::DeployMap { name, source, io_map } => deploy_map(name, source, io_map, ctx).await,
        Effect::Control { name, action } => control(&name, action, ctx).await,
        Effect::SaveSettings { settings, page } => {
            let t = match take(ctx, Ask::Save(Save::Other), Some(Job::Settings(settings))) {
                Ok(t) => t,
                Err(r) if page => {
                    return router::settings_not_saved(page, &ctx.view(), ctx.settings, router::refusal(r).1);
                }
                Err(r) => return router::refused(r),
            };
            match answer(ctx, t).await {
                Some(Answer::Restarting) => router::settings_saved(page, true),
                Some(Answer::NotSaved { .. }) => router::settings_not_saved(
                    page,
                    &ctx.view(),
                    ctx.settings,
                    if unreadable(ctx) {
                        UNREADABLE_SETTINGS
                    } else {
                        "the settings could not be written to flash; nothing was changed and the program is stopped"
                    },
                ),
                _ => router::not_finished("settings save"),
            }
        }
        Effect::FirmwareFetch { fetch } => firmware_fetch(fetch, ctx),
        Effect::FirmwareConfirm => match ota::confirm(ctx).await {
            Ok(ended) => router::firmware_confirmed(ended),
            Err(why) => router::firmware_not_started(&why),
        },
        Effect::CheckIoMap { text, page } => {
            // The record first, then the task: a reader never finds a
            // check that was accepted and is not there.
            let started = helmsman_nodecore::iomap::parse(&text).is_ok_and(|map| {
                state::with(ctx.shared, |live| {
                    if live.check.running {
                        false
                    } else {
                        live.check = helmsman_nodecore::check::Check::begin(&map);
                        true
                    }
                })
            });
            if started {
                crate::check::START.signal(());
                router::check_started(page)
            } else {
                router::check_not_started("a check is already running")
            }
        }
        Effect::SetSim { point, value } => {
            // The image the scan loop hands the program each scan; no
            // device task writes a sim point, so the value stays.
            state::with(ctx.shared, |live| {
                helmsman_nodecore::ioplan::put_at(&mut live.inputs, &point, value);
            });
            router::sim_set(&point.name, value)
        }
        Effect::SetTime { unix_ms } => {
            let up = embassy_time::Instant::now().as_millis();
            state::with(ctx.shared, |live| {
                live.clock_offset_ms = Some(unix_ms.saturating_sub(up));
            });
            router::time_set(unix_ms)
        }
        Effect::ReadWrites { page } => {
            // A copy under the lock: entries hold no text, so it is two
            // blocks of at most 96 small records.
            let (log, offset) = state::with(ctx.shared, |live| (live.writes.clone(), live.clock_offset_ms));
            router::writes(
                &log,
                ctx.shares,
                embassy_time::Instant::now().as_millis(),
                offset,
                page,
            )
        }
        Effect::WriteShare {
            attempt,
            write,
            reply,
        } => {
            let at = embassy_time::Instant::now().as_millis();
            state::with(ctx.shared, |live| {
                if let Some(w) = write {
                    live.out.bank.apply(ctx.shares, &[w]);
                }
                live.writes.push(at, peer, attempt);
            });
            reply
        }
        Effect::SaveIoMap { text, page } => save_io_map(text, page, ctx).await,
    }
}

/// A list save: refused before anything stops unless flash holds the
/// loaded program on the list this boot runs on
/// ([`helmsman_nodecore::program::list_save_allowed`]).
async fn save_io_map(text: String, page: bool, ctx: &Ctx) -> Response {
    let allowed = list_save_allowed_now(ctx);
    if allowed == Some(false) {
        // A store that no longer reads is the truer cause.
        let bad = ctx
            .store
            .lock()
            .await
            .borrow()
            .as_ref()
            .is_none_or(|s| matches!(s.found(), helmsman_nodecore::program::Found::Bad));
        let why = if bad { UNREADABLE_LIST } else { NOT_LOADED_LIST };
        return router::io_map_not_saved(page, &ctx.view(), ctx.settings, why);
    }
    let taken = match allowed {
        None => Err(Refused::Busy),
        Some(_) => take(ctx, Ask::Save(Save::Map), Some(Job::Map(text.clone()))),
    };
    let t = match taken {
        Ok(t) => t,
        Err(r) if page => {
            return router::io_map_not_saved(page, &ctx.view(), ctx.settings, router::refusal(r).1);
        }
        Err(r) => return router::refused(r),
    };
    match answer(ctx, t).await {
        Some(Answer::Restarting) => router::io_map_saved(page, true),
        Some(Answer::NotSaved { .. }) => {
            // A frame whose write failed may still have landed.
            let landed = ctx
                .store
                .lock()
                .await
                .borrow()
                .as_ref()
                .is_some_and(|s| s.program().is_some_and(|p| p.map == text));
            let why = if landed {
                LIST_LANDED
            } else if !list_save_allowed(ctx).await {
                // The scan loop refused it after the program was stopped.
                NOT_LOADED_LIST_STOPPED
            } else if unreadable(ctx) {
                UNREADABLE_LIST
            } else {
                "the list could not be written to flash; nothing was changed and the program is stopped"
            };
            router::io_map_not_saved(page, &ctx.view(), ctx.settings, why)
        }
        _ => router::not_finished("list save"),
    }
}

/// Takes an update while no program runs, and answers at once: the image
/// comes in over seconds, and the reply must not wait for it.
fn firmware_fetch(fetch: FetchRequest, ctx: &Ctx) -> Response {
    let reply = router::firmware_accepted(&fetch);
    match take(ctx, Ask::Update, Some(Job::Update(fetch))) {
        Ok(_) => {
            state::with(ctx.shared, |live| {
                live.fw.fetch = status::Fetch::Fetching { received: 0, size: 0 };
            });
            reply
        }
        Err(r) => router::refused(r),
    }
}

async fn deploy(name: String, source: String, ctx: &Ctx) -> Response {
    let bytes = source.len();
    let (t, was_running, was_loaded) = match take_seen(
        ctx,
        Ask::Deploy,
        Some(Job::Deploy {
            name: name.clone(),
            source,
        }),
    ) {
        Ok(t) => t,
        Err(r) => return router::refused(r),
    };
    let got = answer(ctx, t).await;
    if got.is_none() {
        // Timed out: errors a refusal leaves later are not read.
        let _ = take_errors(ctx, t);
    }
    match got {
        Some(Answer::Running { kept: true }) => router::deployed(&name, bytes),
        Some(Answer::Running { kept: false }) => router::deployed_not_kept(
            &name,
            "too big to keep on flash: it runs until the node restarts, then the program before it is loaded, stopped",
        ),
        Some(Answer::Faulted) => router::faulted_at_start(&name, "deploy"),
        Some(Answer::DeployRefused) => refusal_reply(ctx, t, was_running, was_loaded),
        Some(Answer::NotSaved { stopped_saved }) => {
            router::start_not_saved(&name, Control::Restart, stopped_saved)
        }
        Some(Answer::Cancelled | Answer::Stopped { .. }) => router::cancelled("deploy"),
        _ => router::not_finished("deploy"),
    }
}

async fn deploy_map(name: String, source: String, io_map: String, ctx: &Ctx) -> Response {
    let (t, was_running, was_loaded) = match take_seen(
        ctx,
        Ask::DeployMap,
        Some(Job::DeployMap {
            name: name.clone(),
            source: source.clone(),
            map: io_map.clone(),
        }),
    ) {
        Ok(t) => t,
        Err(r) => return router::refused(r),
    };
    let got = answer(ctx, t).await;
    if got.is_none() {
        let _ = take_errors(ctx, t);
    }
    match got {
        Some(Answer::Restarting) => router::deployed_on_map(&name, &io_map),
        Some(Answer::DeployRefused) => refusal_reply(ctx, t, was_running, was_loaded),
        Some(Answer::NotSaved { .. }) => {
            // A frame whose write failed may still have landed: then the
            // pair is on flash and the next restart loads it.
            let landed = ctx.store.lock().await.borrow().as_ref().is_some_and(|s| {
                s.program()
                    .is_some_and(|p| p.name == name && p.source == source && p.map == io_map)
            });
            if landed {
                Response::error(500, DEPLOY_MAP_LANDED)
            } else {
                router::deploy_on_map_not_saved()
            }
        }
        Some(Answer::Cancelled) => router::cancelled("deploy"),
        _ => router::not_finished("deploy"),
    }
}

/// A deploy that did not compile: nothing changed on a node that was
/// stopped; on one that ran, the reply says what became of its program.
fn refusal_reply(ctx: &Ctx, t: Ticket, was_running: bool, was_loaded: bool) -> Response {
    let errors = take_errors(ctx, t);
    let (name, running, unloaded) = state::with(ctx.shared, |live| {
        let steps = live.steps.as_ref();
        (
            live.module.name.clone(),
            steps.is_some_and(helmsman_nodecore::sequence::Sequence::scans),
            steps
                .and_then(helmsman_nodecore::sequence::Sequence::stopped)
                .is_some_and(|s| s.why == helmsman_nodecore::runstate::Why::NotLoaded),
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

/// Whether flash holds the loaded program on the list this boot runs on
/// (`stored` is what flash holds).
fn list_save_check(ctx: &Ctx, stored: Option<&helmsman_nodecore::program::Stored>) -> bool {
    state::with(ctx.shared, |live| {
        let loaded = (!live.module.source.trim().is_empty())
            .then_some((live.module.name.as_str(), live.module.source.as_str()));
        helmsman_nodecore::program::list_save_ok(stored, loaded, &live.boot_list, live.map_error.is_some() || live.boot_uncompiled)
    })
}

/// [`list_save_check`], waiting for the store.
async fn list_save_allowed(ctx: &Ctx) -> bool {
    let store = ctx.store.lock().await;
    let store = store.borrow();
    list_save_check(ctx, store.as_ref().and_then(|s| s.program()))
}

/// [`list_save_check`] before the request is taken, which must answer at
/// once: `None` while someone else holds the store, which is busy.
fn list_save_allowed_now(ctx: &Ctx) -> Option<bool> {
    ctx.store.try_lock().ok().map(|store| {
        let store = store.borrow();
        list_save_check(ctx, store.as_ref().and_then(|s| s.program()))
    })
}

/// Neither program slot reads ([`helmsman_nodecore::sequence::Sequence::unreadable`]).
fn unreadable(ctx: &Ctx) -> bool {
    state::with(ctx.shared, |live| {
        live.steps
            .as_ref()
            .is_some_and(helmsman_nodecore::sequence::Sequence::unreadable)
    })
}

const DEPLOY_MAP_LANDED: &str = "the node could not confirm that the program and the list were written to flash, but they are there now; it did not restart onto them. The program that was loaded before, if any, is loaded again, stopped, and the new program and list load at the node's next restart. A program deployed before then is stored with the list the node runs on now, which replaces them";
const LIST_LANDED: &str = "the node could not confirm that the list was written to flash, but it is there now; it did not restart onto it. The program is stopped, on the list it had until the node restarts, and the new list loads at the next restart. A program deployed before then is stored with the list the node runs on now, which replaces the new one";
const NOT_LOADED_LIST: &str = "the list was not saved and nothing was changed: the stored program is not the one this node is running, since a deploy did not fit or a save could not be confirmed. Deploy a program that fits, or restart the node, then save the list again";
const NOT_LOADED_LIST_STOPPED: &str = "the list was not saved and the program is stopped: the stored program is not the one this node is running, since a deploy did not fit or a save could not be confirmed. Deploy a program that fits, or restart the node, then save the list again";
const UNREADABLE_SETTINGS: &str = "the program stored on this node cannot be read, so the settings were not saved and nothing was changed. Deploy a program to repair the store, then save the settings again";
const UNREADABLE_LIST: &str = "the program stored on this node cannot be read, so the list was not saved and nothing was changed. Deploy a program with this list to repair the store";

fn take_errors(ctx: &Ctx, t: Ticket) -> Vec<String> {
    state::with(ctx.shared, |live| {
        let at = live.refused.iter().position(|(k, _)| *k == t);
        at.map(|k| live.refused.swap_remove(k).1).unwrap_or_default()
    })
}

async fn control(name: &str, action: Control, ctx: &Ctx) -> Response {
    if action == Control::Stop {
        return stop(ctx).await;
    }
    let ask = if action == Control::Run {
        Ask::Run
    } else {
        Ask::Restart
    };
    let t = match take(ctx, ask, None) {
        Ok(t) => t,
        Err(r) => return router::refused(r),
    };
    match answer(ctx, t).await {
        Some(Answer::Running { .. }) => router::controlled(name, action, "running"),
        Some(Answer::Faulted) => router::faulted_at_start(name, action.name()),
        Some(Answer::NotSaved { stopped_saved }) => router::start_not_saved(name, action, stopped_saved),
        Some(Answer::Cancelled) => router::cancelled(action.name()),
        _ => router::not_finished(action.name()),
    }
}

/// A Stop: taken always. The outputs are zeroed in the same lock hold as
/// the request is taken, and the program it stops is named there.
async fn stop(ctx: &Ctx) -> Response {
    let now = embassy_time::Instant::now().as_millis();
    let t = state::with(ctx.shared, |live| {
        let name = live.module.state.as_ref().map(|_| live.module.name.clone());
        let t = live.steps.as_mut().and_then(|s| s.ask(Ask::Stop, now).ok());
        // Stopped from here on, not from the zero step a tick later.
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
    let got = answer(ctx, t).await;
    let (name, devices) = state::with(ctx.shared, |live| {
        let at = live.stop_names.iter().position(|(k, _)| *k == t);
        let name = at.and_then(|k| live.stop_names.swap_remove(k).1);
        let report = live.zeros.report();
        let devices: Vec<(String, helmsman_nodecore::zeros::Took)> =
            live.devices.iter().map(|d| d.name.clone()).zip(report).collect();
        (name, devices)
    });
    let Some(name) = name else {
        return router::nothing_to_stop();
    };
    let outputs: Vec<(&str, helmsman_nodecore::zeros::Took)> =
        devices.iter().map(|(d, t)| (d.as_str(), *t)).collect();
    match got {
        Some(Answer::Stopped { saved }) => router::stopped(&name, saved, &outputs),
        _ => router::stop_pending(&name),
    }
}
