//! Starts the built `helmsman-nodesim` and talks to it over loopback, the
//! way a page and a test script do. Nothing here knows how it is written.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The token most stand-ins are started with. Odd enough to be found in
/// any text it leaks into.
pub const TOKEN: &str = "tok-7f3a91c2";

/// Longest any wait may take. Never a measure of speed: six copies of the
/// suite run at once, on a busy machine.
pub const LIMIT: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL: Duration = Duration::from_millis(50);

/// Looks until `f` gives a value; panics with `what` and the last reason it
/// did not.
#[track_caller]
pub fn wait<T>(what: &str, mut f: impl FnMut() -> Result<T, String>) -> T {
    let end = Instant::now() + LIMIT;
    loop {
        match f() {
            Ok(v) => return v,
            Err(why) if Instant::now() >= end => panic!("waited {LIMIT:?} for {what}; last seen: {why}"),
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

/// `Ok(())` if `ok`, else `why` for [`wait`] to show.
pub fn when(ok: bool, why: impl std::fmt::Debug) -> Result<(), String> {
    if ok { Ok(()) } else { Err(format!("{why:?}")) }
}

/// A whole HTTP reply.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Reply {
    fn parse(raw: &[u8]) -> Self {
        let shown = String::from_utf8_lossy(raw);
        let end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or_else(|| panic!("a reply with no end to its head: {shown:?}"));
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let status = head
            .strip_prefix("HTTP/1.1 ")
            .and_then(|r| r.get(..3))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("not an HTTP/1.1 status line: {shown:?}"));
        let reply = Self {
            status,
            head,
            body: raw[end + 4..].to_vec(),
        };
        if let Some(n) = reply.header("content-length") {
            assert_eq!(
                n.parse::<usize>().ok(),
                Some(reply.body.len()),
                "a reply cut short or too long: {shown:?}"
            );
        }
        reply
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.split("\r\n").skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    #[track_caller]
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("status {} and not JSON ({e}): {:?}", self.status, self.text()))
    }

    /// Asserts the status and gives the JSON body.
    #[track_caller]
    pub fn expect(&self, status: u16) -> Value {
        assert_eq!(self.status, status, "body: {}", self.text());
        self.json()
    }
}

/// Bounds each read and write by [`LIMIT`]. macOS refuses to set either
/// (`EINVAL`) on a socket its peer has already closed, where no read or
/// write waits anyway.
fn patient(s: &TcpStream) {
    let _ = s.set_read_timeout(Some(LIMIT));
    let _ = s.set_write_timeout(Some(LIMIT));
}

/// Reads to the end of the connection. `None` when not one byte came. A
/// peer that neither answers nor closes fails the test: every path of the
/// firmware ends a connection in seconds.
#[track_caller]
pub fn read_reply(s: &mut TcpStream) -> Option<Reply> {
    patient(s);
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => panic!(
                "neither a whole reply nor a close within {LIMIT:?}; so far: {:?}",
                String::from_utf8_lossy(&out)
            ),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            // Reset: what came before it still counts.
            Err(_) => break,
        }
    }
    (!out.is_empty()).then(|| Reply::parse(&out))
}

/// Sends `raw` and reads the reply; `None` when there was none (refused,
/// reset, or closed without a byte).
#[track_caller]
pub fn try_raw(addr: SocketAddr, raw: &[u8]) -> Option<Reply> {
    let mut s = TcpStream::connect_timeout(&addr, LIMIT).ok()?;
    patient(&s);
    // A peer may answer and close before it has read everything.
    let _ = s.write_all(raw);
    read_reply(&mut s)
}

/// One request's bytes, for the API: it takes any `Host`, as the node
/// does.
pub fn request(
    method: &str,
    path: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: &[u8],
) -> Vec<u8> {
    request_to("skipper", method, path, token, content_type, body)
}

/// One request's bytes, to `host`.
pub fn request_to(
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: &[u8],
) -> Vec<u8> {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(t) = token {
        let _ = write!(head, "Authorization: Bearer {t}\r\n");
    }
    if let Some(t) = content_type {
        let _ = write!(head, "Content-Type: {t}\r\n");
    }
    if !body.is_empty() || method != "GET" {
        let _ = write!(head, "Content-Length: {}\r\n", body.len());
    }
    head.push_str("\r\n");
    let mut raw = head.into_bytes();
    raw.extend_from_slice(body);
    raw
}

/// `text` as a form field's value, every byte escaped.
pub fn escaped(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        let _ = write!(out, "%{b:02X}");
    }
    out
}

/// A directory of this test's own, removed with it.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "nodesim-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    pub fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The binary, tied to a stdin the caller holds.
pub fn command() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_helmsman-nodesim"));
    c.env("HELMSMAN_EXIT_WITH_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Waits for a process to end; kills it and panics if it does not.
#[track_caller]
pub fn wait_exit(child: &mut Child, what: &str) -> ExitStatus {
    let end = Instant::now() + LIMIT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what}: still running after {LIMIT:?}");
        }
        std::thread::sleep(POLL);
    }
}

/// A run that is expected to end by itself: its status, stdout and stderr.
#[track_caller]
pub fn run_to_end(args: &[&str]) -> (ExitStatus, String, String) {
    let mut child = command().args(args).spawn().unwrap();
    let (out, err) = (
        collect(child.stdout.take().unwrap()),
        collect(child.stderr.take().unwrap()),
    );
    let status = wait_exit(&mut child, &format!("helmsman-nodesim {args:?}"));
    (status, out.join().unwrap(), err.join().unwrap())
}

fn collect(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = r.read_to_end(&mut v);
        String::from_utf8_lossy(&v).into_owned()
    })
}

/// What a stand-in is started with.
#[derive(Default)]
pub struct Start<'a> {
    pub token: Option<&'a str>,
    pub map: Option<&'a str>,
    pub program: Option<(&'a str, &'a str)>,
    /// `--reboot-ms`; a short one unless a test looks at the outage.
    pub reboot_ms: Option<u32>,
}

impl<'a> Start<'a> {
    /// With the token, `map` and `program`.
    pub fn with(map: &'a str, program: (&'a str, &'a str)) -> Self {
        Self {
            token: Some(TOKEN),
            map: Some(map),
            program: Some(program),
            reboot_ms: None,
        }
    }

    pub fn reboot_ms(mut self, ms: u32) -> Self {
        self.reboot_ms = Some(ms);
        self
    }

    /// Started: its program loaded and stopped, as every boot leaves it.
    #[track_caller]
    pub fn start(&self) -> Sim {
        Sim::start(self)
    }

    /// Started, and its program then started with Run: no boot starts it
    /// (node.rs:14-16, docs/EDGE.md "A Stop survives any restart").
    #[track_caller]
    pub fn start_running(&self) -> Sim {
        let sim = Sim::start(self);
        let (name, _) = self.program.expect("a program to run");
        sim.run(name);
        sim
    }
}

/// A running stand-in. Dropping it closes its stdin, which ends it.
pub struct Sim {
    child: Child,
    stdin: Option<ChildStdin>,
    pub api: SocketAddr,
    pub control: SocketAddr,
    /// Everything it has printed, stdout and stderr.
    said: Arc<Mutex<String>>,
    _files: Scratch,
}

impl Drop for Sim {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pump(r: impl Read + Send + 'static, said: Arc<Mutex<String>>, first: Option<mpsc::Sender<String>>) {
    std::thread::spawn(move || {
        let mut first = first;
        for line in BufReader::new(r).lines() {
            let Ok(line) = line else { break };
            {
                let mut said = said.lock().unwrap();
                said.push_str(&line);
                said.push('\n');
            }
            if let Some(tx) = first.take() {
                let _ = tx.send(line);
            }
        }
    });
}

impl Sim {
    #[track_caller]
    fn start(o: &Start<'_>) -> Self {
        let files = Scratch::new();
        let mut c = command();
        c.args(["--listen", "127.0.0.1:0", "--control", "127.0.0.1:0"]);
        c.args(["--reboot-ms", &o.reboot_ms.unwrap_or(100).to_string()]);
        if let Some(t) = o.token {
            c.args(["--token", t]);
        }
        if let Some(m) = o.map {
            c.arg("--io-map").arg(files.file("io.map", m));
        }
        if let Some((name, source)) = o.program {
            let path = files.file("program.st", source);
            c.arg("--program").arg(format!("{name}={}", path.display()));
        }
        let mut child = c.spawn().unwrap();
        let stdin = child.stdin.take();
        let said = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = mpsc::channel();
        pump(child.stderr.take().unwrap(), Arc::clone(&said), None);
        pump(child.stdout.take().unwrap(), Arc::clone(&said), Some(tx));
        let Ok(line) = rx.recv_timeout(LIMIT) else {
            let status = child.kill().and_then(|()| child.wait());
            // Copied out first: a panic that held the lock would take the
            // thread that reads the output down with it.
            let said = said.lock().unwrap().clone();
            panic!(
                "no ready line on stdout (a JSON object with the api and control addresses); it ended with {status:?} and said:\n{said}"
            );
        };
        let ready: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("the ready line is not JSON ({e}): {line:?}"));
        let addr = |k: &str| -> SocketAddr {
            ready[k]
                .as_str()
                .and_then(|a| a.parse().ok())
                .unwrap_or_else(|| panic!("no {k} address in the ready line {line:?}"))
        };
        Self {
            api: addr("api"),
            control: addr("control"),
            child,
            stdin,
            said,
            _files: files,
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }

    /// Closes its stdin and waits for it to end.
    #[track_caller]
    pub fn close_stdin(&mut self) -> ExitStatus {
        drop(self.stdin.take());
        wait_exit(&mut self.child, "a stand-in whose stdin closed")
    }

    /// A request that may go unanswered.
    #[track_caller]
    pub fn attempt(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        ctype: Option<&str>,
        body: &str,
    ) -> Option<Reply> {
        try_raw(self.api, &request(method, path, token, ctype, body.as_bytes()))
    }

    /// A request that must be answered.
    #[track_caller]
    pub fn ask(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        ctype: Option<&str>,
        body: &str,
    ) -> Reply {
        self.attempt(method, path, token, ctype, body)
            .unwrap_or_else(|| panic!("no reply to {method} {path}; the stand-in said:\n{}", self.said()))
    }

    #[track_caller]
    pub fn get(&self, path: &str) -> Value {
        self.ask("GET", path, None, None, "").expect(200)
    }

    #[track_caller]
    pub fn deploy(&self, name: &str, source: &str) -> Reply {
        self.ask(
            "PUT",
            &format!("/api/modules/{name}"),
            Some(TOKEN),
            Some("text/plain"),
            source,
        )
    }

    /// `run`, `stop` or `restart`.
    #[track_caller]
    pub fn control(&self, name: &str, action: &str) -> Reply {
        self.ask(
            "POST",
            &format!("/api/modules/{name}/{action}"),
            Some(TOKEN),
            None,
            "",
        )
    }

    /// Sets a sim input and checks the reply.
    #[track_caller]
    pub fn set(&self, name: &str, value: impl Into<Value>) {
        let value = value.into();
        let j = self
            .ask(
                "PUT",
                &format!("/api/signals/{name}"),
                Some(TOKEN),
                Some("application/json"),
                &json!({ "value": value }).to_string(),
            )
            .expect(200);
        assert_eq!(j["value"], value, "{j}");
    }

    /// A signal as `GET /api/signals` lists it (ST names have no case).
    #[track_caller]
    pub fn signal(&self, name: &str) -> Value {
        find(&self.get("/api/signals"), name)
    }

    /// Waits for a signal to read `value`. After a deploy the list is the
    /// old program's until the next refresh (node.rs:656-685), so a port of
    /// the new one may not be in it yet.
    #[track_caller]
    pub fn wait_signal(&self, name: &str, value: impl Into<Value>) {
        let value = value.into();
        wait(&format!("signal {name} to read {value}"), || {
            let list = self.get("/api/signals");
            let s = found(&list, name).ok_or_else(|| format!("no {name} in {list}"))?;
            when(s["value"] == value, s)
        });
    }

    /// Opens the values stream.
    #[track_caller]
    pub fn events(&self) -> Events {
        let mut sock = TcpStream::connect_timeout(&self.api, LIMIT).unwrap();
        sock.write_all(&request("GET", "/api/events", None, None, b""))
            .unwrap();
        let mut e = Events {
            sock,
            buf: Vec::new(),
        };
        let head = e
            .until(b"\r\n\r\n")
            .unwrap_or_else(|| panic!("the values stream closed before its head"));
        assert!(
            head.starts_with("HTTP/1.1 200 OK\r\n") && head.contains("Content-Type: text/event-stream\r\n"),
            "{head}"
        );
        e
    }

    /// A request to the control port, which must be answered.
    #[track_caller]
    pub fn ctl(&self, method: &str, path: &str, body: &str) -> Reply {
        let ctype = (!body.is_empty()).then_some("application/json");
        let host = self.control.to_string();
        let raw = request_to(&host, method, path, None, ctype, body.as_bytes());
        try_raw(self.control, &raw).unwrap_or_else(|| {
            panic!(
                "no reply to {method} {path} on the control port; the stand-in said:\n{}",
                self.said()
            )
        })
    }

    /// Sets the hold (`"store"` or `"step"`), or lets it go (`None`). The
    /// reply comes once it is in force.
    #[track_caller]
    pub fn hold(&self, hold: Option<&str>) {
        let r = self.ctl("POST", "/scan", &json!({ "hold": hold }).to_string());
        assert_eq!(r.status, 200, "POST /scan {hold:?}: {}", r.text());
    }

    /// The hold, and the step it keeps from ending: `compile`, `restore`,
    /// `write`, `change` or null.
    #[track_caller]
    pub fn scan(&self) -> Value {
        self.ctl("GET", "/scan", "").expect(200)
    }

    /// Waits until the hold keeps `step` from ending.
    #[track_caller]
    pub fn wait_waiting(&self, step: &str) {
        wait(&format!("the hold to keep a {step} waiting"), || {
            let s = self.scan();
            when(s["waiting"] == step, s)
        });
    }

    /// Moves the node's clock on by `ms` (the one requests are taken by).
    #[track_caller]
    pub fn advance(&self, ms: u64) {
        let r = self.ctl("POST", "/clock", &json!({ "advance_ms": ms }).to_string());
        assert_eq!(r.status, 200, "POST /clock {ms}: {}", r.text());
    }

    /// `GET /api/node`.
    #[track_caller]
    pub fn node(&self) -> Value {
        self.get("/api/node")
    }

    /// `GET /api/node`'s `stopped`: `{"why", "saved"}`, or null.
    #[track_caller]
    pub fn stopped(&self) -> Value {
        let n = self.node();
        n.get("stopped")
            .unwrap_or_else(|| panic!("no stopped in {n}"))
            .clone()
    }

    /// Waits until `GET /api/node` says stopped, for `why`, and `saved`.
    #[track_caller]
    pub fn wait_stopped(&self, why: &str, saved: bool) {
        let want = json!({ "why": why, "saved": saved });
        wait(&format!("the node to say stopped {want}"), || {
            let s = self.stopped();
            when(s == want, s)
        });
    }

    /// Run, which must start the program.
    #[track_caller]
    pub fn run(&self, name: &str) {
        let j = self.control(name, "run").expect(200);
        assert_eq!(j["status"]["state"], "running", "{j}");
        self.wait_run("running");
    }

    /// `POST /api/deploy`: a program with its list, against `base`, the
    /// list the sender read.
    #[track_caller]
    pub fn deploy_with(&self, name: &str, source: &str, io_map: &str, base: &str) -> Reply {
        let body = json!({
            "name": name,
            "source": source,
            "io_map": io_map,
            "base_io_map_sha256": sha256(base),
        });
        self.ask(
            "POST",
            "/api/deploy",
            Some(TOKEN),
            Some("application/json"),
            &body.to_string(),
        )
    }

    #[track_caller]
    pub fn state(&self) -> Value {
        self.ctl("GET", "/state", "").expect(200)
    }

    #[track_caller]
    pub fn boots(&self) -> u64 {
        let s = self.state();
        s["boots"].as_u64().unwrap_or_else(|| panic!("no boots in {s}"))
    }

    #[track_caller]
    pub fn scans(&self) -> u64 {
        let s = self.state();
        s["scans"].as_u64().unwrap_or_else(|| panic!("no scans in {s}"))
    }

    /// Waits until at least `n` more scans have run.
    #[track_caller]
    pub fn wait_scans(&self, n: u64) {
        let from = self.scans();
        wait(&format!("{n} scans after scan {from}"), || {
            let s = self.state();
            when(s["scans"].as_u64().is_some_and(|now| now >= from + n), s)
        });
    }

    #[track_caller]
    pub fn wait_run(&self, run: &str) -> Value {
        wait(&format!("run state {run}"), || {
            let s = self.state();
            if s["run"] == run {
                Ok(s)
            } else {
                Err(s.to_string())
            }
        })
    }

    /// What the node drives onto its devices and sim outputs right now, by
    /// point name: the output image, not what `/api/signals` last said.
    #[track_caller]
    pub fn output(&self, name: &str) -> Value {
        let o = self.ctl("GET", "/outputs", "").expect(200);
        let v = o.get(name).unwrap_or_else(|| panic!("no output {name} in {o}"));
        v.clone()
    }

    #[track_caller]
    pub fn wait_output(&self, name: &str, value: impl Into<Value>) {
        let value = value.into();
        wait(&format!("output {name} to be driven to {value}"), || {
            let o = self.output(name);
            when(o == value, o)
        });
    }

    #[track_caller]
    pub fn device(&self, body: &Value) {
        let r = self.ctl("POST", "/devices", &body.to_string());
        assert_eq!(r.status, 200, "POST /devices {body}: {}", r.text());
    }

    #[track_caller]
    pub fn fault(&self, body: &Value) {
        let r = self.ctl("POST", "/faults", &body.to_string());
        assert_eq!(r.status, 200, "POST /faults {body}: {}", r.text());
    }

    /// The requests the API has seen, as `"METHOD path status"`.
    #[track_caller]
    pub fn log(&self) -> Vec<String> {
        let j = self.ctl("GET", "/log", "").expect(200);
        j.as_array()
            .unwrap_or_else(|| panic!("the log is not a list: {j}"))
            .iter()
            .map(|e| {
                format!(
                    "{} {} {}",
                    e["method"].as_str().unwrap_or("?"),
                    e["path"].as_str().unwrap_or("?"),
                    e["status"]
                )
            })
            .collect()
    }

    /// How many times the log holds `line`.
    #[track_caller]
    pub fn logged(&self, line: &str) -> usize {
        self.log().iter().filter(|l| *l == line).count()
    }

    /// Waits until boot `n` is up and its API answers.
    #[track_caller]
    pub fn wait_boot(&self, n: u64) {
        wait(&format!("boot {n} to serve its API"), || {
            let s = self.state();
            when(s["boots"] == n, &s)?;
            match self.attempt("GET", "/api/node", None, None, "") {
                Some(r) => when(r.status == 200, r),
                None => Err("no reply from the API".into()),
            }
        });
    }

    /// Puts `pages` on the list of pages that may control the Skipper
    /// without sign-in (`PUT /api/settings` with the token), waits for the
    /// restart every settings save is, and gives the list as it reads back
    /// (docs/EDGE.md, "Pages that may control the Skipper without
    /// sign-in"). The program comes back stopped, as after any save.
    #[track_caller]
    pub fn list_pages(&self, pages: &[&str]) -> Value {
        let n = self.boots();
        let body = json!({ "pages": pages }).to_string();
        let r = self.ask(
            "PUT",
            "/api/settings",
            Some(TOKEN),
            Some("application/json"),
            &body,
        );
        assert_eq!(r.status, 200, "listing {pages:?}: {}", r.text());
        self.wait_boot(n + 1);
        self.get("/api/settings")["pages"].clone()
    }

    /// Cuts the power; its reply comes once the API is down.
    #[track_caller]
    pub fn cut_power(&self) {
        let r = self.ctl("POST", "/power-cycle", "");
        assert_eq!(r.status, 200, "{}", r.text());
    }

    /// Cuts the power and waits for the next boot.
    #[track_caller]
    pub fn power_cycle(&self) {
        let n = self.boots();
        self.cut_power();
        self.wait_boot(n + 1);
    }

    #[track_caller]
    pub fn start_check(&self, map: &str) -> Reply {
        self.ask("POST", "/api/io_map/check", Some(TOKEN), Some("text/plain"), map)
    }

    /// The check's record once it has finished.
    #[track_caller]
    pub fn wait_checked(&self) -> Value {
        wait("the check to finish", || {
            let c = self.get("/api/io_map/check");
            if c["state"] == "done" {
                Ok(c)
            } else {
                Err(c.to_string())
            }
        })
    }

    /// Checks `map` and expects every device to answer.
    #[track_caller]
    pub fn pass_check(&self, map: &str) {
        assert_eq!(self.start_check(map).status, 202);
        let c = self.wait_checked();
        assert_eq!(c["may_save"], true, "{c}");
    }

    #[track_caller]
    pub fn put_map(&self, map: &str) -> Reply {
        self.ask("PUT", "/api/io_map", Some(TOKEN), Some("text/plain"), map)
    }

    /// Checks and saves `map`, and waits out the restart.
    #[track_caller]
    pub fn save(&self, map: &str) {
        let n = self.boots();
        self.pass_check(map);
        let r = self.put_map(map);
        assert_eq!(r.status, 200, "{}", r.text());
        self.wait_boot(n + 1);
    }

    /// The map the node runs.
    #[track_caller]
    pub fn map_text(&self) -> String {
        let j = self.get("/api/io_map");
        j["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text in {j}"))
            .to_string()
    }

    /// The source of module `name`, byte for byte.
    #[track_caller]
    pub fn source(&self, name: &str) -> String {
        let j = self.get(&format!("/api/modules/{name}"));
        j["source"]
            .as_str()
            .unwrap_or_else(|| panic!("no source in {j}"))
            .to_string()
    }
}

/// The SHA-256 a node gives a list's text (`GET /api/io_map`'s `sha256`).
pub fn sha256(text: &str) -> String {
    helmsman_nodecore::api::text_sha256(text)
}

/// The entry named `name` in a list of named things (ST names have no
/// case), if there is one.
fn found<'a>(list: &'a Value, name: &str) -> Option<&'a Value> {
    list.as_array()?
        .iter()
        .find(|s| s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// The entry named `name` in a list of named things.
#[track_caller]
pub fn find(list: &Value, name: &str) -> Value {
    found(list, name)
        .unwrap_or_else(|| panic!("no {name} in {list}"))
        .clone()
}

/// An open values stream.
pub struct Events {
    sock: TcpStream,
    buf: Vec<u8>,
}

impl Events {
    /// Reads past the next `mark`; `None` once the stream has ended.
    #[track_caller]
    fn until(&mut self, mark: &[u8]) -> Option<String> {
        patient(&self.sock);
        loop {
            if let Some(at) = self.buf.windows(mark.len()).position(|w| w == mark) {
                let rest = self.buf.split_off(at + mark.len());
                let got = std::mem::replace(&mut self.buf, rest);
                return Some(String::from_utf8_lossy(&got).into_owned());
            }
            let mut chunk = [0u8; 4096];
            match self.sock.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    panic!("the values stream said nothing and stayed open for {LIMIT:?}")
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }

    /// The next `values` event, or `None` once the stream has ended.
    #[track_caller]
    pub fn try_next(&mut self) -> Option<Value> {
        let frame = self.until(b"\n\n")?;
        let data = frame
            .strip_prefix("event: values\ndata: ")
            .unwrap_or_else(|| panic!("not a values event: {frame:?}"));
        Some(serde_json::from_str(data.trim_end()).unwrap_or_else(|e| panic!("{e}: {data:?}")))
    }

    #[track_caller]
    pub fn next(&mut self) -> Value {
        self.try_next()
            .unwrap_or_else(|| panic!("the values stream ended"))
    }

    /// The next `n` events, each newer than the one before.
    #[track_caller]
    pub fn take(&mut self, n: usize) -> Vec<Value> {
        let got: Vec<Value> = (0..n).map(|_| self.next()).collect();
        for w in got.windows(2) {
            assert!(
                w[1]["seq"].as_u64() > w[0]["seq"].as_u64(),
                "each event is a new publication: {w:?}"
            );
        }
        got
    }

    /// Reads on until the stream ends.
    #[track_caller]
    pub fn wait_end(&mut self) {
        let end = Instant::now() + LIMIT;
        while self.try_next().is_some() {
            assert!(Instant::now() < end, "the values stream went on for {LIMIT:?}");
        }
    }
}
