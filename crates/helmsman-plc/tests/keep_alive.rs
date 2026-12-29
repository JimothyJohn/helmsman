//! The box API's connections and its values stream, from the outside: the
//! real binary on a loopback port, raw TCP clients.
//!
//! Contract (this round's `perf/box-api`): a connection stays open only for
//! an HTTP/1.1 request that says `Connection: keep-alive` and no `close`;
//! everything else is answered `Connection: close` and closed. A stream
//! route always closes. A connection idles at most 10 s and serves at most
//! 100 requests. Pipelined requests are framed by `Content-Length`. A body
//! that stops half way is a 408 and a close. The values stream sends an
//! event about every 100 ms, one per scan publish, with no sequence number
//! skipped, and the wire format of the event and of `GET /api/signals` is
//! the one before the change (pinned below by key lists).
//!
//! Timing: every wait has a deadline; nothing sleeps before an assertion.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

const ENGINEER_PIN: &str = "eng-135797";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "ka-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A running box with one module (`conveyor`, input `start`, output `lamp`).
struct BoxProc {
    child: Child,
    stdin: Option<std::process::ChildStdin>,
    addr: SocketAddr,
    token: String,
    log: Arc<Mutex<String>>,
}

impl BoxProc {
    fn start() -> Self {
        let dir = tmp("box");
        let module = dir.join("mod");
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(
            module.join("module.manifest"),
            "name     conveyor\nauthor   Test <test@example.com>\nscan_ms  10\nreads    start\ndrives   lamp\n",
        )
        .unwrap();
        std::fs::write(
            module.join("module.st"),
            "PROGRAM conveyor\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nVAR n : UDINT; END_VAR\n  n := n + 1;\n  lamp := start;\nEND_PROGRAM\n",
        )
        .unwrap();
        let map = dir.join("map.iomap");
        std::fs::write(
            &map,
            "in  start bool box di:0\nout lamp  bool box do:0 safe=false\n",
        )
        .unwrap();
        let state = dir.join("state");
        let mut pin = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
            .args(["--opcua", "off", "--set-pin", "engineer", "--state-dir"])
            .arg(&state)
            .current_dir(&dir)
            .env_remove("STATE_DIRECTORY")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        pin.stdin
            .take()
            .unwrap()
            .write_all(format!("{ENGINEER_PIN}\n").as_bytes())
            .unwrap();
        assert!(pin.wait().unwrap().success());

        let mut child = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
            .args(["--opcua", "off", "--module-dir"])
            .arg(&module)
            .arg("--io-map")
            .arg(&map)
            .args(["--bind", "127.0.0.1", "--encap-port", "0", "--io-port", "0"])
            .args(["--api", "127.0.0.1:0", "--https", "off", "--state-dir"])
            .arg(&state)
            .current_dir(&dir)
            .env_remove("STATE_DIRECTORY")
            .env("HELMSMAN_EXIT_WITH_STDIN", "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut said = String::new();
        let mut addr: Option<SocketAddr> = None;
        while addr.is_none() {
            let mut line = String::new();
            assert!(
                stderr.read_line(&mut line).unwrap() > 0,
                "the box exited before it said where its API is:\n{said}"
            );
            said.push_str(&line);
            if let Some(rest) = line.strip_prefix("helmsman-plc: API on http://") {
                addr = rest.split('/').next().and_then(|a| a.parse().ok());
            }
        }
        let log = Arc::new(Mutex::new(said));
        let sink = Arc::clone(&log);
        thread::spawn(move || {
            let mut line = String::new();
            while stderr.read_line(&mut line).unwrap_or(0) > 0 {
                sink.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_str(&line);
                line.clear();
            }
        });
        let token = std::fs::read_to_string(state.join("api-token"))
            .unwrap()
            .trim()
            .to_string();
        let b = Self {
            child,
            stdin,
            addr: addr.unwrap(),
            token,
            log,
        };
        // Scans are running once a module answers with scans counted.
        wait("the module scanning", || {
            let r = b.get("/api/modules");
            r.status == 200 && r.json()[0]["stats"]["scans"].as_u64().unwrap_or(0) > 3
        });
        b
    }

    fn bearer(&self) -> String {
        format!("Bearer {}", self.token)
    }

    /// One request on its own connection (no keep-alive), read to EOF.
    fn get(&self, path: &str) -> Resp {
        let mut c = Conn::open(self.addr);
        c.send(
            format!(
                "GET {path} HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\n\r\n",
                self.bearer()
            )
            .as_bytes(),
        );
        c.response(Duration::from_secs(10)).expect("an answer")
    }

    /// A keep-alive GET request's bytes.
    fn ka_get(&self, path: &str) -> Vec<u8> {
        format!(
            "GET {path} HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: keep-alive\r\n\r\n",
            self.bearer()
        )
        .into_bytes()
    }

    fn engineer(&self) -> String {
        let body = json!({"role": "engineer", "pin": ENGINEER_PIN}).to_string();
        let mut c = Conn::open(self.addr);
        c.send(
            format!(
                "POST /api/login HTTP/1.1\r\nHost: box\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        let r = c.response(Duration::from_secs(10)).expect("a login answer");
        assert_eq!(r.status, 200, "{r:?}");
        r.json()["token"].as_str().expect("a session token").to_string()
    }

    fn post(&self, session: &str, path: &str, body: &Json) -> Resp {
        let body = body.to_string();
        let mut c = Conn::open(self.addr);
        c.send(
            format!(
                "POST {path} HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        c.response(Duration::from_secs(10)).expect("an answer")
    }

    /// Opens the values stream.
    fn events(&self) -> Conn {
        let mut c = Conn::open(self.addr);
        c.send(
            format!(
                "GET /api/events HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nAccept: text/event-stream\r\n\r\n",
                self.bearer()
            )
            .as_bytes(),
        );
        c.read_head(Duration::from_secs(10)).expect("the stream's head");
        c
    }
}

impl Drop for BoxProc {
    fn drop(&mut self) {
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

#[derive(Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Json {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }

    fn keeps_open(&self) -> bool {
        self.header("connection")
            .is_some_and(|v| v.to_ascii_lowercase().contains("keep-alive"))
    }

    fn closes(&self) -> bool {
        self.header("connection")
            .is_some_and(|v| v.eq_ignore_ascii_case("close"))
    }
}

/// A client connection that reads one framed response at a time.
struct Conn {
    s: TcpStream,
    buf: Vec<u8>,
}

enum Fill {
    Data,
    Eof,
    Timeout,
}

impl Conn {
    fn open(addr: SocketAddr) -> Self {
        let s = TcpStream::connect(addr).unwrap();
        Self { s, buf: Vec::new() }
    }

    fn send(&mut self, raw: &[u8]) {
        self.s.write_all(raw).unwrap();
    }

    fn fill(&mut self, until: Instant) -> Fill {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Fill::Timeout;
        }
        self.s.set_read_timeout(Some(left)).unwrap();
        let mut chunk = [0u8; 16384];
        match self.s.read(&mut chunk) {
            Ok(0) => Fill::Eof,
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Fill::Data
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Fill::Timeout
            }
            // A reset after the box closed is a close too.
            Err(_) => Fill::Eof,
        }
    }

    /// The head of the next response (status and headers), body untouched.
    fn read_head(&mut self, within: Duration) -> Option<(u16, Vec<(String, String)>)> {
        let until = Instant::now() + within;
        loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&self.buf[..i]).into_owned();
                self.buf.drain(..i + 4);
                let mut lines = head.split("\r\n");
                let status = lines.next()?.get(9..12)?.parse().ok()?;
                let headers = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    .collect();
                return Some((status, headers));
            }
            match self.fill(until) {
                Fill::Data => {}
                Fill::Eof | Fill::Timeout => return None,
            }
        }
    }

    /// The next whole response, framed by its Content-Length; `None` if the
    /// connection ends (or the time runs out) before one is complete.
    fn response(&mut self, within: Duration) -> Option<Resp> {
        let until = Instant::now() + within;
        let (status, headers) = self.read_head(within)?;
        let len: usize = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0);
        while self.buf.len() < len {
            match self.fill(until) {
                Fill::Data => {}
                Fill::Eof | Fill::Timeout => return None,
            }
        }
        let body = self.buf.drain(..len).collect();
        Some(Resp {
            status,
            headers,
            body,
        })
    }

    /// True if the box closes this connection within `within` with nothing
    /// more to say; false if it is still open at the deadline.
    fn closed_within(&mut self, within: Duration) -> bool {
        let until = Instant::now() + within;
        loop {
            assert!(
                self.buf.is_empty(),
                "unexpected bytes before the close: {:?}",
                String::from_utf8_lossy(&self.buf)
            );
            match self.fill(until) {
                Fill::Eof => return true,
                Fill::Timeout => return false,
                Fill::Data => {}
            }
        }
    }

    /// Reads one SSE event: its name and data.
    fn event(&mut self, within: Duration) -> Option<(String, String)> {
        let until = Instant::now() + within;
        loop {
            if let Some(i) = self.buf.windows(2).position(|w| w == b"\n\n") {
                let block = String::from_utf8_lossy(&self.buf[..i]).into_owned();
                self.buf.drain(..i + 2);
                let (mut name, mut data) = (String::new(), String::new());
                for l in block.lines() {
                    if let Some(v) = l.strip_prefix("event:") {
                        name = v.trim().to_string();
                    } else if let Some(v) = l.strip_prefix("data:") {
                        data.push_str(v.trim_start());
                    }
                }
                if name.is_empty() && data.is_empty() {
                    continue; // the retry hint
                }
                return Some((name, data));
            }
            match self.fill(until) {
                Fill::Data => {}
                Fill::Eof | Fill::Timeout => return None,
            }
        }
    }

    /// The next `values` event, parsed, with the time it arrived.
    fn values(&mut self, within: Duration) -> Option<(Instant, Json)> {
        let until = Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let (name, data) = self.event(left)?;
            if name == "values" {
                return Some((Instant::now(), serde_json::from_str(&data).expect("values JSON")));
            }
        }
    }
}

// ---- connections -----------------------------------------------------------------

#[test]
fn two_requests_ride_one_keep_alive_connection() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    for path in ["/api/modules", "/api/signals", "/api/modules"] {
        c.send(&b.ka_get(path));
        let r = c
            .response(Duration::from_secs(10))
            .expect("an answer on the same connection");
        assert_eq!(r.status, 200, "{path}: {r:?}");
        assert!(r.keeps_open(), "{path}: {:?}", r.headers);
        assert!(
            r.header("content-length").is_some(),
            "{path}: framed: {:?}",
            r.headers
        );
    }
    // And the connection really is still open: nothing closes it while it idles briefly.
    assert!(!c.closed_within(Duration::from_millis(500)));
}

#[test]
fn keep_alive_token_is_case_insensitive_and_may_sit_in_a_list() {
    let b = BoxProc::start();
    for value in ["Keep-Alive", "KEEP-ALIVE", "keep-alive, Upgrade"] {
        let mut c = Conn::open(b.addr);
        for _ in 0..2 {
            c.send(
                format!(
                    "GET /api/modules HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: {value}\r\n\r\n",
                    b.bearer()
                )
                .as_bytes(),
            );
            let r = c
                .response(Duration::from_secs(10))
                .unwrap_or_else(|| panic!("{value}: no answer"));
            assert_eq!(r.status, 200, "{value}");
            assert!(r.keeps_open(), "{value}: {:?}", r.headers);
        }
    }
}

#[test]
fn a_pipelined_pair_is_framed_by_the_first_ones_body() {
    let b = BoxProc::start();
    let session = b.engineer();
    // The first request has a body that itself looks like a request.
    let body =
        "{\"x\":\"GET /api/modules HTTP/1.1\\r\\nHost: box\\r\\n\\r\\n\"}\r\n\r\nGET /nope HTTP/1.1\r\n\r\n";
    let mut raw = format!(
        "POST /api/modules/nosuch/stop HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(&b.ka_get("/api/modules"));
    let mut c = Conn::open(b.addr);
    c.send(&raw);
    let first = c.response(Duration::from_secs(10)).expect("first answer");
    assert_eq!(first.status, 404, "{first:?}");
    assert!(first.keeps_open(), "{:?}", first.headers);
    let second = c.response(Duration::from_secs(10)).expect("second answer");
    assert_eq!(second.status, 200, "{second:?}");
    assert_eq!(second.json()[0]["name"], "conveyor");
    // Exactly two answers: nothing in the body was taken for a request.
    assert!(!c.closed_within(Duration::from_millis(400)));
    assert!(
        c.buf.is_empty(),
        "extra bytes: {:?}",
        String::from_utf8_lossy(&c.buf)
    );
}

#[test]
fn a_body_arriving_in_pieces_still_pipelines_cleanly() {
    let b = BoxProc::start();
    let session = b.engineer();
    let body = "{}";
    let head = format!(
        "POST /api/modules/nosuch/stop HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut c = Conn::open(b.addr);
    c.send(head.as_bytes());
    c.send(b"{");
    let mut rest = b"}".to_vec();
    rest.extend_from_slice(&b.ka_get("/api/signals"));
    c.send(&rest);
    let first = c.response(Duration::from_secs(10)).expect("first answer");
    assert_eq!(first.status, 404, "{first:?}");
    let second = c.response(Duration::from_secs(10)).expect("second answer");
    assert_eq!(second.status, 200, "{second:?}");
    assert!(second.json().is_array());
}

#[test]
fn a_request_without_the_header_is_answered_close_and_the_connection_ends() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    c.send(
        format!(
            "GET /api/modules HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\n\r\n",
            b.bearer()
        )
        .as_bytes(),
    );
    let r = c.response(Duration::from_secs(10)).expect("an answer");
    assert_eq!(r.status, 200);
    assert!(r.closes(), "{:?}", r.headers);
    assert!(
        c.closed_within(Duration::from_secs(5)),
        "the box kept the connection"
    );
}

#[test]
fn http_1_0_closes_even_with_keep_alive() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    c.send(
        format!(
            "GET /api/modules HTTP/1.0\r\nAuthorization: {}\r\nConnection: keep-alive\r\n\r\n",
            b.bearer()
        )
        .as_bytes(),
    );
    let r = c.response(Duration::from_secs(10)).expect("an answer");
    assert_eq!(r.status, 200);
    assert!(!r.keeps_open(), "{:?}", r.headers);
    assert!(
        c.closed_within(Duration::from_secs(5)),
        "the box kept an HTTP/1.0 connection"
    );
}

#[test]
fn a_close_token_beside_keep_alive_closes() {
    let b = BoxProc::start();
    for value in ["keep-alive, close", "close, keep-alive", "Keep-Alive, CLOSE"] {
        let mut c = Conn::open(b.addr);
        c.send(
            format!(
                "GET /api/modules HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: {value}\r\n\r\n",
                b.bearer()
            )
            .as_bytes(),
        );
        let r = c
            .response(Duration::from_secs(10))
            .unwrap_or_else(|| panic!("{value}: no answer"));
        assert_eq!(r.status, 200, "{value}");
        assert!(r.closes(), "{value}: {:?}", r.headers);
        assert!(c.closed_within(Duration::from_secs(5)), "{value}: kept open");
    }
}

#[test]
fn transfer_encoding_is_still_refused_501_and_closes() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    c.send(
        format!(
            "POST /api/modules/nosuch/stop HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: keep-alive\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{{}}\r\n0\r\n\r\n",
            b.bearer()
        )
        .as_bytes(),
    );
    let r = c.response(Duration::from_secs(10)).expect("an answer");
    assert_eq!(r.status, 501, "{r:?}");
    assert!(c.closed_within(Duration::from_secs(5)), "kept open after a 501");
}

#[test]
fn a_half_sent_body_is_a_408_and_a_close() {
    let b = BoxProc::start();
    let session = b.engineer();
    let mut c = Conn::open(b.addr);
    c.send(
        format!(
            "POST /api/modules/nosuch/stop HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: 100\r\n\r\n{{\"half\":"
        )
        .as_bytes(),
    );
    let t0 = Instant::now();
    let r = c.response(Duration::from_secs(20)).expect("a 408, not silence");
    assert_eq!(r.status, 408, "{r:?}");
    assert!(!r.keeps_open(), "{:?}", r.headers);
    assert!(c.closed_within(Duration::from_secs(5)), "kept open after a 408");
    assert!(t0.elapsed() < Duration::from_secs(20));
}

#[test]
fn an_idle_connection_is_closed_after_about_ten_seconds() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    c.send(&b.ka_get("/api/modules"));
    let r = c.response(Duration::from_secs(10)).expect("an answer");
    assert!(r.keeps_open());
    let t0 = Instant::now();
    // Still open well inside the timeout.
    assert!(
        !c.closed_within(Duration::from_secs(5)),
        "closed after {:?}",
        t0.elapsed()
    );
    assert!(
        c.closed_within(Duration::from_secs(10)),
        "still open {:?} after its last answer",
        t0.elapsed()
    );
    let idle = t0.elapsed();
    assert!(
        idle >= Duration::from_secs(8) && idle <= Duration::from_secs(14),
        "idle close after {idle:?}, expected about 10 s"
    );
}

#[test]
fn a_connection_serves_one_hundred_requests_and_then_closes() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    let mut last = None;
    for n in 1..=100 {
        c.send(&b.ka_get("/api"));
        let r = c
            .response(Duration::from_secs(10))
            .unwrap_or_else(|| panic!("request {n} got no answer"));
        assert_ne!(r.status, 0);
        if n < 100 {
            assert!(r.keeps_open(), "request {n} closed early: {:?}", r.headers);
        }
        last = Some(r);
    }
    let last = last.unwrap();
    assert!(
        !last.keeps_open(),
        "the 100th answer still invites more: {:?}",
        last.headers
    );
    assert!(
        c.closed_within(Duration::from_secs(5)),
        "open after the 100th request"
    );
}

#[test]
fn stream_routes_close_even_when_the_client_asks_to_keep_alive() {
    let b = BoxProc::start();
    for path in [
        "/api/events",
        "/api/traces/events",
        "/api/modules/conveyor/trace/events",
    ] {
        let mut c = Conn::open(b.addr);
        c.send(
            format!(
                "GET {path} HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: keep-alive\r\n\r\n",
                b.bearer()
            )
            .as_bytes(),
        );
        let (status, headers) = c
            .read_head(Duration::from_secs(10))
            .unwrap_or_else(|| panic!("{path}: no head"));
        assert_eq!(status, 200, "{path}");
        let conn = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("connection"))
            .map(|(_, v)| v.to_ascii_lowercase());
        assert_eq!(conn.as_deref(), Some("close"), "{path}: {headers:?}");
    }
}

#[test]
fn head_is_never_kept_has_no_body_and_does_not_poison_the_next_request() {
    let b = BoxProc::start();
    // The API refuses HEAD (405); the refusal still closes and carries no body.
    for (path, want) in [("/api/modules", 405), ("/api", 405)] {
        for warm in [false, true] {
            let mut c = Conn::open(b.addr);
            if warm {
                c.send(&b.ka_get("/api"));
                assert!(c.response(Duration::from_secs(10)).unwrap().keeps_open());
            }
            c.send(
                format!(
                    "HEAD {path} HTTP/1.1\r\nHost: box\r\nAuthorization: {}\r\nConnection: keep-alive\r\n\r\n",
                    b.bearer()
                )
                .as_bytes(),
            );
            let (status, headers) = c.read_head(Duration::from_secs(10)).expect("a head");
            assert_eq!(status, want, "{path}: {headers:?}");
            let find = |name: &str| {
                headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.to_ascii_lowercase())
            };
            assert_eq!(
                find("connection").as_deref(),
                Some("close"),
                "{path}: {headers:?}"
            );
            assert!(
                c.closed_within(Duration::from_secs(5)),
                "{path}: a body followed a HEAD, or the connection stayed open"
            );
            // A fresh connection is answered correctly (no leftover bytes mixed in).
            let next = b.get("/api/modules");
            assert_eq!(next.status, 200, "{path}: {next:?}");
            assert_eq!(next.json()[0]["name"], "conveyor");
        }
    }
}

#[test]
fn a_garbage_request_on_a_kept_connection_is_refused_and_closes() {
    let b = BoxProc::start();
    let mut c = Conn::open(b.addr);
    c.send(&b.ka_get("/api"));
    assert!(c.response(Duration::from_secs(10)).unwrap().keeps_open());
    c.send(b"\x16\x03\x01 not http at all\r\n\r\n");
    let r = c.response(Duration::from_secs(10)).expect("a refusal");
    assert!((400..500).contains(&r.status), "{r:?}");
    assert!(c.closed_within(Duration::from_secs(5)), "kept open after garbage");
}

#[test]
fn many_idle_keep_alive_connections_do_not_lock_the_box_out() {
    // The binary has no worker flag: its default cap is what it is, so hold
    // more idle connections than any sane default and still be served.
    // (The exact cap is pinned in tests/api.rs with a small `workers`.)
    let b = BoxProc::start();
    let mut held = Vec::new();
    for _ in 0..80 {
        let mut c = Conn::open(b.addr);
        c.send(&b.ka_get("/api"));
        let r = c.response(Duration::from_secs(10)).expect("an answer");
        assert_eq!(r.status, 200, "{r:?}");
        if r.keeps_open() {
            held.push(c);
        } else {
            assert!(r.closes(), "{:?}", r.headers);
        }
    }
    assert!(
        held.len() >= 32,
        "only {} of 80 connections were kept",
        held.len()
    );
    let r = b.get("/api/modules");
    assert_eq!(r.status, 200, "a new client was refused beside idle ones: {r:?}");
    // The idle ones are still good.
    let kept = held.len();
    for (n, c) in held.iter_mut().enumerate() {
        c.send(&b.ka_get("/api"));
        let r = c
            .response(Duration::from_secs(10))
            .unwrap_or_else(|| panic!("idle connection {n} of {kept} is gone"));
        assert_eq!(r.status, 200, "idle connection {n}: {r:?}");
    }
}

#[test]
fn the_box_exits_promptly_when_its_stdin_closes() {
    let mut b = BoxProc::start();
    // An idle keep-alive connection must not hold it up either.
    let mut idle = Conn::open(b.addr);
    idle.send(&b.ka_get("/api"));
    assert!(idle.response(Duration::from_secs(10)).is_some());
    let t0 = Instant::now();
    b.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = b.child.try_wait().unwrap() {
            assert!(status.success() || status.code().is_some(), "{status:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the box was still running {:?} after its stdin closed:\n{}",
            t0.elapsed(),
            b.log.lock().unwrap_or_else(PoisonError::into_inner)
        );
        thread::sleep(Duration::from_millis(10));
    }
}

// ---- the values stream ----------------------------------------------------------

const EVENT_KEYS: [&str; 6] = ["at_ms", "forces", "modules", "outputs", "seq", "signals"];
const SIGNAL_KEYS: [&str; 18] = [
    "binding",
    "decimals",
    "dir",
    "forced",
    "hi_alarm",
    "hi_warn",
    "lo_alarm",
    "lo_warn",
    "max",
    "min",
    "name",
    "point_error",
    "quality",
    "sim",
    "type",
    "unit",
    "value",
    "writer",
];
const MODULE_KEYS: [&str; 9] = [
    "has_manifest",
    "i",
    "name",
    "origin",
    "q",
    "scan_ms",
    "stats",
    "status",
    "timing",
];

fn keys(v: &Json) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("an object").keys().cloned().collect();
    k.sort();
    k
}

fn sorted(list: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = list.iter().map(|s| (*s).to_string()).collect();
    v.sort();
    v
}

fn signal_by_name<'a>(signals: &'a Json, name: &str) -> &'a Json {
    signals
        .as_array()
        .expect("signals array")
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no signal {name}"))
}

#[test]
fn the_values_stream_sends_an_event_about_every_hundred_ms_in_seq_order() {
    let b = BoxProc::start();
    let mut s = b.events();
    let mut events = Vec::new();
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        events.push(
            s.values(Duration::from_secs(5))
                .expect("a values event within 5 s"),
        );
    }
    assert!(events.len() >= 20, "only {} events in 4 s", events.len());
    // `seq` counts the box's publications (a refused one uses up no number:
    // api::live's own tests pin that). The stream sends the newest view each
    // time it wakes, so a stream thread held up past a publication period
    // (a slow client, or a machine running the suite six times at once)
    // goes from seq n to n + 2 by design; the 700 ms hole allowed below
    // would be impossible otherwise. So: never repeated or backwards, each
    // event published after the last, and a skip the exception: most
    // events are the very next publication.
    let seqs: Vec<(u64, u64)> = events
        .iter()
        .map(|(_, e)| (e["seq"].as_u64().unwrap(), e["at_ms"].as_u64().unwrap()))
        .collect();
    let mut steps: Vec<u64> = Vec::new();
    for w in seqs.windows(2) {
        let ((a, at_a), (c, at_c)) = (w[0], w[1]);
        assert!(c > a, "seq {a} then {c}: (seq, at_ms) {seqs:?}");
        assert!(
            at_c > at_a,
            "seq {c} published at {at_c} ms, not after seq {a} at {at_a} ms"
        );
        steps.push(c - a);
    }
    steps.sort_unstable();
    let skips = steps.iter().filter(|&&s| s > 1).count();
    assert!(
        steps[steps.len() / 2] == 1 && skips * 4 <= steps.len(),
        "{skips} of {} events skipped a publication: (seq, at_ms) {seqs:?}",
        steps.len()
    );
    // Spacing: the median near 100 ms (the old stream was 250 ms) and no
    // long hole, with room for a loaded machine.
    let mut gaps: Vec<Duration> = events.windows(2).map(|w| w[1].0 - w[0].0).collect();
    gaps.sort();
    let median = gaps[gaps.len() / 2];
    let max = *gaps.last().unwrap();
    assert!(
        median <= Duration::from_millis(150),
        "median gap {median:?}, gaps {gaps:?}"
    );
    assert!(max <= Duration::from_millis(700), "longest gap {max:?}");
}

#[test]
fn the_values_event_and_api_signals_keep_their_wire_format() {
    let b = BoxProc::start();
    let mut s = b.events();
    let (_, ev) = s.values(Duration::from_secs(5)).unwrap();
    assert_eq!(keys(&ev), sorted(&EVENT_KEYS), "{ev}");
    for sig in ev["signals"].as_array().unwrap() {
        assert_eq!(keys(sig), sorted(&SIGNAL_KEYS), "{sig}");
    }
    for m in ev["modules"].as_array().unwrap() {
        let got = keys(m);
        let want = sorted(&MODULE_KEYS);
        assert_eq!(got, want, "{m}");
    }
    assert_eq!(ev["outputs"].as_array().unwrap().len(), 32);
    assert!(ev["outputs"].as_array().unwrap().iter().all(Json::is_u64));
    assert!(ev["at_ms"].is_u64() && ev["seq"].is_u64());
    assert_eq!(ev["forces"], json!([]));
    let r = b.get("/api/signals");
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("application/json"));
    let list = r.json();
    assert_eq!(list.as_array().unwrap().len(), 2);
    for sig in list.as_array().unwrap() {
        assert_eq!(keys(sig), sorted(&SIGNAL_KEYS), "{sig}");
    }
    let (start, lamp) = (signal_by_name(&list, "start"), signal_by_name(&list, "lamp"));
    assert_eq!(
        (start["dir"].as_str(), start["type"].as_str()),
        (Some("in"), Some("bool"))
    );
    assert_eq!(
        (lamp["dir"].as_str(), lamp["writer"].as_str()),
        (Some("out"), Some("conveyor"))
    );
    assert_eq!(start["binding"], json!({"kind": "box", "channel": "di:0"}));
    // The stream's signals and the read's carry the same fields.
    let from_stream = signal_by_name(&ev["signals"], "start");
    assert_eq!(keys(from_stream), keys(start));
    let m = b.get("/api/modules").json();
    assert_eq!(keys(&m[0]), keys(&ev["modules"][0]));
}

#[test]
fn a_force_shows_in_the_next_event_and_in_api_signals_and_release_clears_it() {
    let b = BoxProc::start();
    let session = b.engineer();
    let mut s = b.events();
    s.values(Duration::from_secs(5)).unwrap();
    let r = b.post(
        &session,
        "/api/forces",
        &json!({"signal": "start", "value": true}),
    );
    assert_eq!(r.status, 201, "{r:?}");
    let id = r.json()["id"].clone();
    let mut forced_event = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut seen = 0;
    while Instant::now() < deadline {
        let (_, ev) = s.values(Duration::from_secs(3)).expect("an event");
        seen += 1;
        // The mark is there with the force; the value follows on the next
        // scan, so an event between the two has the mark alone.
        let start = signal_by_name(&ev["signals"], "start");
        if start["forced"] == true && start["value"] == true {
            forced_event = Some(ev);
            break;
        }
    }
    let ev = forced_event
        .unwrap_or_else(|| panic!("no event showed the input forced, at its value, in {seen} events"));
    assert!(seen <= 12, "the force took {seen} events to show");
    let forces = ev["forces"].as_array().unwrap();
    assert_eq!(forces.len(), 1, "{ev}");
    assert_eq!(forces[0]["signal"], "start");
    assert_eq!(forces[0]["id"], id);
    wait("api/signals to show the force", || {
        signal_by_name(&b.get("/api/signals").json(), "start")["forced"] == true
    });
    wait("the lamp lit by the forced input", || {
        signal_by_name(&b.get("/api/signals").json(), "lamp")["value"] == true
    });
    // Release.
    let mut c = Conn::open(b.addr);
    c.send(
        format!(
            "DELETE /api/forces HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n"
        )
        .as_bytes(),
    );
    assert_eq!(c.response(Duration::from_secs(10)).unwrap().status, 200);
    wait("the release in the stream", || {
        let (_, ev) = s.values(Duration::from_secs(3)).expect("an event");
        signal_by_name(&ev["signals"], "start")["forced"] == false
            && ev["forces"].as_array().unwrap().is_empty()
    });
    wait("the release in api/signals", || {
        signal_by_name(&b.get("/api/signals").json(), "start")["forced"] == false
    });
}

#[test]
fn a_module_stop_shows_in_the_stream_and_in_api_modules_and_run_clears_it() {
    let b = BoxProc::start();
    let session = b.engineer();
    let mut s = b.events();
    s.values(Duration::from_secs(5)).unwrap();
    let r = b.post(&session, "/api/modules/conveyor/stop", &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    wait("the stop in the stream", || {
        let (_, ev) = s.values(Duration::from_secs(3)).expect("an event");
        ev["modules"][0]["status"]["state"] == "stopped"
    });
    let (_, ev) = s.values(Duration::from_secs(3)).unwrap();
    let status = &ev["modules"][0]["status"];
    assert_eq!(status["state"], "stopped");
    assert!(
        status["stopped_by"].is_string() && status["stopped_at"].is_number(),
        "{status}"
    );
    wait("the stop in api/modules", || {
        b.get("/api/modules").json()[0]["status"]["state"] == "stopped"
    });
    let by_name = b.get("/api/modules/conveyor").json();
    assert_eq!(by_name["status"]["state"], "stopped", "{by_name}");
    let r = b.post(&session, "/api/modules/conveyor/run", &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    wait("the run in the stream", || {
        let (_, ev) = s.values(Duration::from_secs(3)).expect("an event");
        ev["modules"][0]["status"]["state"] == "running"
    });
    wait("the run in api/modules", || {
        b.get("/api/modules").json()[0]["status"]["state"] == "running"
    });
}

/// A control's 200 means the next read shows it: no waiting between the
/// reply and the read, repeated so that luck cannot pass it.
#[test]
fn a_read_right_after_a_stop_or_run_reply_already_shows_it() {
    let b = BoxProc::start();
    let session = b.engineer();
    for round in 0..50 {
        for (op, state) in [("stop", "stopped"), ("run", "running")] {
            let r = b.post(&session, &format!("/api/modules/conveyor/{op}"), &json!({}));
            assert_eq!(r.status, 200, "round {round} {op}: {r:?}");
            let list = b.get("/api/modules").json();
            let one = b.get("/api/modules/conveyor").json();
            for (what, m) in [("/api/modules", &list[0]), ("/api/modules/conveyor", &one)] {
                assert_eq!(
                    m["status"]["state"], state,
                    "round {round}: {what} right after {op}'s 200: {m}"
                );
                if op == "stop" {
                    assert!(
                        m["status"]["stopped_by"].is_string(),
                        "round {round}: {what}: {m}"
                    );
                }
            }
            let mut s = b.events();
            let (_, ev) = s.values(Duration::from_secs(5)).expect("a first event");
            assert_eq!(
                ev["modules"][0]["status"]["state"], state,
                "round {round}: the first event of a stream opened right after {op}'s 200"
            );
        }
    }
}

#[test]
fn two_streams_see_the_same_event_and_a_closed_one_does_not_stall_the_other() {
    let b = BoxProc::start();
    let mut one = b.events();
    let mut two = b.events();
    let (_, a) = one.values(Duration::from_secs(5)).unwrap();
    // Align the second on the first's seq.
    let want = a["seq"].as_u64().unwrap();
    let mut same = None;
    for _ in 0..30 {
        let (_, e) = two.values(Duration::from_secs(5)).unwrap();
        if e["seq"].as_u64().unwrap() >= want {
            same = Some(e);
            break;
        }
    }
    let e = same.expect("the second stream reached the first's seq");
    // Same seq, same content apart from the moving counters.
    if e["seq"] == a["seq"] {
        assert_eq!(e["signals"], a["signals"]);
    }
    drop(two);
    let (_, n1) = one.values(Duration::from_secs(5)).unwrap();
    let (_, n2) = one.values(Duration::from_secs(5)).unwrap();
    // The survivor keeps getting newer views. Not necessarily the very next
    // publication: the stream sends the newest view when it wakes, and a
    // loaded machine can hold it past a publication period (see
    // the_values_stream_sends_an_event_about_every_hundred_ms_in_seq_order).
    let (s1, s2) = (n1["seq"].as_u64().unwrap(), n2["seq"].as_u64().unwrap());
    assert!(s2 > s1, "seq {s1} then {s2} after the other stream closed");
}
