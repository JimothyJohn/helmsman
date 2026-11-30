//! The control port: the test tool's own JSON interface, on a second
//! loopback port. Nothing here is the firmware's; it arms faults, sets what
//! the stand-in's devices answer, and reads back what the node did. It
//! sends no CORS header, so a page cannot reach it.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use helmsman_nodecore::api::{SignalValue, State};
use helmsman_nodecore::http::{self, Read as HttpRead, Request, Response};
use helmsman_nodecore::iomap::Dir;
use helmsman_nodecore::ioplan;
use serde_json::{Value, json};

use crate::api::READ_TIMEOUT;
use crate::node::{Answer, DEFAULT_DOWN, Fault, Mode, Sim, Step, lock};

/// A cap on a delay (the brief: 600000 ms).
const MAX_DELAY_MS: u64 = 600_000;

pub fn accept_loop(sim: &Arc<Sim>, listener: &TcpListener) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let sim = Arc::clone(sim);
        std::thread::spawn(move || serve(&sim, stream));
    }
}

fn serve(sim: &Arc<Sim>, mut stream: TcpStream) {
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
    let reply = route(sim, &request);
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
            lock(&sim.faults).clear();
            sim.release_delayed();
            Response::json(200, &json!({"cleared": true}))
        }
        ("/devices", "POST") => answer(sim, &req.body),
        ("/devices", "DELETE") => {
            lock(&sim.answers).clear();
            apply_answers(sim);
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
            if sim.reboot() {
                Response::json(200, &json!({"rebooting": true}))
            } else {
                Response::error(409, "the node is already resetting")
            }
        }
        ("/faults" | "/devices" | "/outputs" | "/log" | "/state" | "/power-cycle", _) => {
            Response::error(405, "method not allowed")
        }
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
        Some("refuse") if ms.is_none() => Mode::Refuse,
        Some("drop") if ms.is_none() => Mode::Drop,
        Some("refuse" | "drop") => return bad("ms is for a delay only"),
        Some("delay") => match ms {
            Some(ms) => Mode::Delay(ms),
            None => return bad("a delay needs ms"),
        },
        _ => return bad("mode is refuse, delay or drop"),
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
    apply_answers(sim);
    Response::json(200, &json!({"set": true}))
}

/// Puts the answers on the running links: a down answer drops the link
/// with its error, an up one brings it back (a Modbus device with no
/// points stays unknown, io.rs:236-241), a hold leaves it. A finished
/// check does not change.
fn apply_answers(sim: &Sim) {
    let boot = sim.current();
    boot.with(|live| {
        for (k, d) in live.devices.iter_mut().enumerate() {
            let no_points = matches!(
                boot.map.plan(k),
                helmsman_nodecore::ioplan::Plan::Modbus(p) if p.reads.is_empty() && p.writes.is_empty()
            );
            match sim.answer(&d.name) {
                Answer::Down(e) => {
                    d.up = Some(false);
                    d.error = Some(e.unwrap_or_else(|| DEFAULT_DOWN.to_string()));
                }
                Answer::Up => {
                    d.up = if no_points { None } else { Some(true) };
                    d.error = None;
                }
                Answer::Hold => {}
            }
        }
    });
}

/// `GET /outputs`: every `out` point of the running map, from the driven
/// output image (what the I/O tasks write to the devices), not from the
/// signals list.
fn outputs(sim: &Sim) -> Response {
    let boot = sim.current();
    let mut out = serde_json::Map::new();
    boot.with(|live| {
        for point in boot.map.points.iter().filter(|p| p.dir == Dir::Out) {
            let v = match ioplan::value_at(&live.outputs, point) {
                Some(SignalValue::Bool(b)) => json!(b),
                Some(SignalValue::Int(i)) => json!(i),
                Some(SignalValue::Real(x)) => json!(x),
                None => Value::Null,
            };
            out.insert(point.name.clone(), v);
        }
    });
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
        &json!({"boots": sim.boots.load(Ordering::SeqCst), "module": module, "run": run, "scans": scans}),
    )
}
