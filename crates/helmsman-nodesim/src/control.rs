//! The control port: the test tool's own JSON interface, on a second
//! loopback port. Nothing here is the firmware's; it arms faults, sets what
//! the stand-in's devices answer, holds the scan loop, moves the node's
//! clock, spoils the flash, and reads back what the node did.
//!
//! A page in a browser can still send it requests (a form or a `fetch`
//! with `no-cors` goes out; only the reply is hidden from the page), so
//! every request with an `Origin` header, or without exactly one `Host`
//! that is this port's own loopback address, is refused (403) before it
//! does anything. It sends no CORS header.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use helmsman_nodecore::api::{SignalValue, State};
use helmsman_nodecore::http::{self, Read as HttpRead, Request, Response};
use helmsman_nodecore::iomap::Dir;
use helmsman_nodecore::ioplan;
use serde_json::{Value, json};

use helmsman_nodecore::restart::Cause;

use crate::api::READ_TIMEOUT;
use crate::node::{Answer, Fault, Hold, Mode, Sim, Step, lock};

/// A cap on a delay (the brief: 600000 ms).
const MAX_DELAY_MS: u64 = 600_000;
/// The most `POST /clock` moves the node's clock at once: a day.
const MAX_ADVANCE_MS: u64 = 86_400_000;

pub fn accept_loop(sim: &Arc<Sim>, listener: &TcpListener, own: SocketAddr) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let sim = Arc::clone(sim);
        std::thread::spawn(move || serve(&sim, stream, own));
    }
}

/// A request from a page, or one sent to a name or port that is not this
/// one: refused before it does anything.
fn foreign(req: &Request, own: SocketAddr) -> bool {
    if req.headers.iter().any(|(n, _)| n == "origin") {
        return true;
    }
    let mut hosts = req.headers.iter().filter(|(n, _)| n == "host").map(|(_, v)| v);
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return true;
    };
    !host.eq_ignore_ascii_case(&own.to_string())
}

fn serve(sim: &Arc<Sim>, mut stream: TcpStream, own: SocketAddr) {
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
                return send(&mut stream, &Response::error(431, "request head too long"));
            }
            Err(http::HttpError::BodyTooLong) => {
                return send(&mut stream, &Response::error(413, "request body too long"));
            }
            Err(http::HttpError::Malformed) => {
                return send(&mut stream, &Response::error(400, "malformed request"));
            }
        }
    };
    let reply = if foreign(&request, own) {
        Response::error(
            403,
            "the control port takes requests only from a tool on this machine, sent to its own address",
        )
    } else {
        route(sim, &request)
    };
    send(&mut stream, &reply);
}

/// The reply without the CORS headers `Response::encode` adds.
fn encode_plain(r: &Response) -> Vec<u8> {
    let bytes = r.encode();
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return bytes;
    };
    let (head, body) = bytes.split_at(end + 4);
    let head = String::from_utf8_lossy(head);
    let mut out: Vec<u8> = head
        .split("\r\n")
        .filter(|l| !l.to_ascii_lowercase().starts_with("access-control-"))
        .collect::<Vec<_>>()
        .join("\r\n")
        .into_bytes();
    out.extend_from_slice(body);
    out
}

fn send(stream: &mut TcpStream, r: &Response) {
    let _ = stream.write_all(&encode_plain(r));
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut sink = [0u8; 512];
    for _ in 0..3 {
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn bad(why: &str) -> Response {
    Response::error(400, why)
}

fn route(sim: &Arc<Sim>, req: &Request) -> Response {
    let method = req.method.as_str();
    match (req.path.as_str(), method) {
        ("/faults", "POST") => arm(sim, &req.body),
        ("/faults", "DELETE") => {
            sim.clear_faults();
            Response::json(200, &json!({"cleared": true}))
        }
        ("/devices", "POST") => answer(sim, &req.body),
        ("/devices", "DELETE") => {
            lock(&sim.answers).clear();
            Response::json(200, &json!({"cleared": true}))
        }
        ("/outputs", "GET") => outputs(sim),
        ("/log", "GET") => {
            let log = lock(&sim.log);
            let rows: Vec<Value> = log
                .iter()
                .map(|e| json!({"method": e.method, "path": e.path, "status": e.status}))
                .collect();
            Response::json(200, &Value::Array(rows))
        }
        ("/state", "GET") => state(sim),
        ("/power-cycle", "POST") => {
            if sim.reboot(Cause::PowerOn) {
                Response::json(200, &json!({"rebooting": true}))
            } else {
                Response::error(409, "the node is already resetting")
            }
        }
        ("/scan", "POST") => hold(sim, &req.body),
        ("/scan", "GET") => scan(sim),
        ("/clock", "POST") => clock(sim, &req.body),
        ("/flash", "POST") => flash(sim, &req.body),
        (
            "/faults" | "/devices" | "/outputs" | "/log" | "/state" | "/power-cycle" | "/scan" | "/clock"
            | "/flash",
            _,
        ) => Response::error(405, "method not allowed"),
        _ => Response::error(404, "not found"),
    }
}

fn object(body: &[u8]) -> Result<serde_json::Map<String, Value>, Response> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err(bad("want a JSON object")),
        Err(_) => Err(bad("body is not JSON")),
    }
}

/// `POST /faults`.
fn arm(sim: &Sim, body: &[u8]) -> Response {
    let obj = match object(body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if let Some(k) = obj
        .keys()
        .find(|k| !matches!(k.as_str(), "step" | "mode" | "ms" | "times"))
    {
        return bad(&format!("unknown key {k:?}"));
    }
    let Some(step) = obj.get("step").and_then(Value::as_str).and_then(Step::parse) else {
        return bad("step is deploy, check, save, control or module");
    };
    let ms = match obj.get("ms") {
        None => None,
        Some(v) => match v.as_u64() {
            Some(ms) if ms <= MAX_DELAY_MS => Some(ms),
            _ => return bad("ms is a whole number up to 600000"),
        },
    };
    let mode = match obj.get("mode").and_then(Value::as_str) {
        Some("refuse" | "refuse_written" | "half" | "drop") if ms.is_some() => {
            return bad("ms is for a delay only");
        }
        // Deploys and controls are refused by the node itself (a program
        // that does not compile, a busy or restarting node), not here.
        Some("refuse") if matches!(step, Step::Deploy | Step::Control) => {
            return bad("refuse is for check, save and module");
        }
        Some("refuse") => Mode::Refuse,
        Some("refuse_written" | "half") if step != Step::Save => {
            return bad("refuse_written and half are for save only");
        }
        Some("refuse_written") => Mode::RefuseWritten,
        Some("half") => Mode::Half,
        Some("drop") => Mode::Drop,
        Some("delay") => match ms {
            Some(ms) => Mode::Delay(ms),
            None => return bad("a delay needs ms"),
        },
        _ => return bad("mode is refuse, refuse_written, half, delay or drop"),
    };
    let times = match obj.get("times") {
        None => 1,
        Some(v) => match v.as_u64() {
            Some(t) if t >= 1 => t,
            _ => return bad("times is a whole number from 1"),
        },
    };
    lock(&sim.faults).insert(step, Fault { mode, times });
    Response::json(200, &json!({"armed": true}))
}

/// `POST /devices`.
fn answer(sim: &Sim, body: &[u8]) -> Response {
    let obj = match object(body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if let Some(k) = obj
        .keys()
        .find(|k| !matches!(k.as_str(), "name" | "answer" | "error"))
    {
        return bad(&format!("unknown key {k:?}"));
    }
    let Some(name) = obj.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) else {
        return bad("name is a device's name");
    };
    let error = match obj.get("error") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return bad("error is text"),
    };
    let answer = match obj.get("answer").and_then(Value::as_str) {
        Some("up") if error.is_none() => Answer::Up,
        Some("hold") if error.is_none() => Answer::Hold,
        Some("up" | "hold") => return bad("error is for a down answer only"),
        Some("down") => Answer::Down(error),
        _ => return bad("answer is up, down or hold"),
    };
    lock(&sim.answers).insert(name.to_string(), answer);
    // The link tasks take it up at the next scan tick (node::links).
    Response::json(200, &json!({"set": true}))
}

/// `GET /outputs`: every `out` point of the running map, from the driven
/// output image (what the I/O tasks write to the devices), not from the
/// signals list.
fn outputs(sim: &Sim) -> Response {
    let boot = sim.current();
    let mut out = serde_json::Map::new();
    let sent = boot.with(|live| live.out.get());
    {
        for point in boot.map.points.iter().filter(|p| p.dir == Dir::Out) {
            let v = match ioplan::value_at(&sent, point) {
                Some(SignalValue::Bool(b)) => json!(b),
                Some(SignalValue::Int(i)) => json!(i),
                Some(SignalValue::Real(x)) => json!(x),
                None => Value::Null,
            };
            out.insert(point.name.clone(), v);
        }
    }
    Response::json(200, &Value::Object(out))
}

/// `GET /state`.
fn state(sim: &Sim) -> Response {
    let boot = sim.current();
    let (module, run, scans) = boot.with(|live| {
        let run = match &live.module.state {
            None => "none",
            Some(State::Running | State::Starting | State::Held) => "running",
            Some(State::Stopped) => "stopped",
            Some(State::Faulted(_)) => "faulted",
        };
        let module = live.module.state.as_ref().map(|_| live.module.name.clone());
        (module, run, live.module.scans)
    });
    Response::json(
        200,
        &json!({"boots": boot.number, "module": module, "run": run, "scans": scans}),
    )
}

/// `POST /scan`: exactly `{"hold": "store" | "step" | null}`.
fn hold(sim: &Sim, body: &[u8]) -> Response {
    let obj = match object(body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if obj.len() != 1 {
        return bad("want {\"hold\": \"store\" | \"step\" | null} and nothing else");
    }
    let hold = match obj.get("hold") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if s == "store" => Some(Hold::Store),
        Some(Value::String(s)) if s == "step" => Some(Hold::Step),
        _ => return bad("hold is \"store\", \"step\" or null"),
    };
    if !sim.ask_hold(hold) {
        return Response::error(409, "the node is restarting; ask for a hold once it is back");
    }
    Response::json(200, &json!({"hold": hold.map(Hold::word)}))
}

/// `GET /scan`: the hold, and the slow step that waits on it.
fn scan(sim: &Sim) -> Response {
    let hold = sim.hold();
    let waiting = if sim.rebooting.load(Ordering::SeqCst) {
        None
    } else {
        *lock(&sim.current().waiting)
    };
    Response::json(200, &json!({"hold": hold.map(Hold::word), "waiting": waiting}))
}

/// `POST /clock`: exactly `{"advance_ms": N}`, 1 to a day.
fn clock(sim: &Sim, body: &[u8]) -> Response {
    let obj = match object(body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if obj.len() != 1 {
        return bad("want {\"advance_ms\": N} and nothing else");
    }
    let Some(n) = obj
        .get("advance_ms")
        .and_then(Value::as_u64)
        .filter(|n| (1..=MAX_ADVANCE_MS).contains(n))
    else {
        return bad("advance_ms is a whole number of ms from 1 to 86400000");
    };
    let boot = sim.current();
    let now = boot.advance_ms.fetch_add(n, Ordering::SeqCst) + n;
    Response::json(200, &json!({"advanced_ms": now}))
}

/// `POST /flash`: exactly `{"program": "unreadable"}`: both program slots
/// fail their check from now on (the node finds out at its next read).
fn flash(sim: &Sim, body: &[u8]) -> Response {
    let obj = match object(body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if obj.len() != 1 || obj.get("program").and_then(Value::as_str) != Some("unreadable") {
        return bad("want {\"program\": \"unreadable\"}");
    }
    lock(&sim.flash).spoil_program_slots();
    Response::json(200, &json!({"program": "unreadable"}))
}
