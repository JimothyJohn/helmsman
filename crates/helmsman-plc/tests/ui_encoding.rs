//! Precompressed canvas assets served by the box (`--ui DIR`), end to end:
//! the real binary and a UI directory whose `.wasm` / `.js` files have
//! `.br` / `.gz` siblings. Which one a request gets by its
//! `Accept-Encoding`, the headers that go with it, and that a sibling is
//! never reachable by name, never replaces HTML, and is ignored when it
//! is a symlink or not smaller.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const EXIT_WITH_STDIN: &str = "HELMSMAN_EXIT_WITH_STDIN";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

const FULL_WASM: &str = "full-0123456789abcdef_bg.wasm";
const FULL_JS: &str = "full-0123456789abcdef.js";
const GZ_ONLY: &str = "gzonly-0123456789abcdef_bg.wasm";
const BIG_SIB: &str = "bigsib-0123456789abcdef_bg.wasm";
const LINKED: &str = "linked-0123456789abcdef_bg.wasm";
const TMP_ONLY: &str = "tmponly-0123456789abcdef_bg.wasm";
const PLAIN: &str = "plain-0123456789abcdef_bg.wasm";

const INDEX: &str = "<!doctype html><html><head>\
<script type=\"module\">import init from '/full-0123456789abcdef.js';await init();</script>\
</head><body><canvas id=\"canvas\"></canvas></body></html>";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "uienc-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compressible, deterministic bytes that start like a wasm module.
fn wasm_bytes() -> Vec<u8> {
    let mut b = b"\0asm\x01\0\0\0".to_vec();
    let mut i: u32 = 0;
    while b.len() < 200_000 {
        b.extend_from_slice(format!("func{} local.get {}\n", i % 97, i % 13).as_bytes());
        i += 1;
    }
    b
}

fn js_bytes() -> Vec<u8> {
    "export function f(x) { return x + 1; }\n"
        .repeat(2000)
        .into_bytes()
}

/// `tool args... < data` into bytes, or None when the tool is not installed.
fn pipe(tool: &str, args: &[&str], data: &[u8]) -> Option<Vec<u8>> {
    let mut c = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = c.stdin.take().unwrap();
    let data = data.to_vec();
    let t = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let mut out = Vec::new();
    c.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    t.join().unwrap();
    c.wait().unwrap().success().then_some(out)
}

fn gz(data: &[u8]) -> Vec<u8> {
    pipe("gzip", &["-9", "-n", "-c"], data).expect("the gzip tool")
}

/// A real brotli stream when the tool is there, else bytes that are only
/// smaller than the original (the box sends a sibling verbatim).
fn br(data: &[u8]) -> (Vec<u8>, bool) {
    match pipe("brotli", &["-c", "-q", "5"], data) {
        Some(b) => (b, true),
        None => (b"not-really-brotli".to_vec(), false),
    }
}

struct Dist {
    ui: PathBuf,
    real_br: bool,
}

fn dist() -> Dist {
    let root = tmp("dir");
    let ui = root.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), INDEX).unwrap();
    std::fs::write(ui.join("index.html.gz"), gz(INDEX.as_bytes())).unwrap();
    std::fs::write(ui.join("index.html.br"), b"hostile").unwrap();

    let w = wasm_bytes();
    let j = js_bytes();
    let (wbr, real_br) = br(&w);
    std::fs::write(ui.join(FULL_WASM), &w).unwrap();
    std::fs::write(ui.join(format!("{FULL_WASM}.gz")), gz(&w)).unwrap();
    std::fs::write(ui.join(format!("{FULL_WASM}.br")), &wbr).unwrap();
    std::fs::write(ui.join(FULL_JS), &j).unwrap();
    std::fs::write(ui.join(format!("{FULL_JS}.gz")), gz(&j)).unwrap();
    std::fs::write(ui.join(format!("{FULL_JS}.br")), br(&j).0).unwrap();

    std::fs::write(ui.join(GZ_ONLY), &w).unwrap();
    std::fs::write(ui.join(format!("{GZ_ONLY}.gz")), gz(&w)).unwrap();

    // Siblings that are not smaller: one bigger, one the same size.
    std::fs::write(ui.join(BIG_SIB), &w).unwrap();
    let mut bigger = w.clone();
    bigger.push(0);
    std::fs::write(ui.join(format!("{BIG_SIB}.br")), bigger).unwrap();
    std::fs::write(ui.join(format!("{BIG_SIB}.gz")), &w).unwrap();

    std::fs::write(ui.join(PLAIN), &w).unwrap();

    // Only a half-written sibling exists, as precompress leaves it mid-run.
    std::fs::write(ui.join(TMP_ONLY), &w).unwrap();
    std::fs::write(ui.join(format!("{TMP_ONLY}.gz.tmp")), gz(&w)).unwrap();
    std::fs::write(ui.join(format!("{FULL_WASM}.gz.tmp")), b"half-written").unwrap();
    std::fs::write(ui.join(format!("{FULL_WASM}.br.tmp")), b"half-written").unwrap();

    // A smaller, valid sibling, but reached through a symlink.
    std::fs::write(ui.join(LINKED), &w).unwrap();
    std::fs::write(root.join("elsewhere.gz"), gz(&w)).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("elsewhere.gz"), ui.join(format!("{LINKED}.gz"))).unwrap();
    Dist { ui, real_br }
}

struct Plc {
    child: Child,
    addr: SocketAddr,
}

impl Drop for Plc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(ui: &Path) -> Plc {
    let mut child = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("programs/echo.st"))
        .args(["--bind", "127.0.0.1", "--encap-port", "0", "--io-port", "0"])
        .args(["--opcua", "off", "--api", "127.0.0.1:0"])
        .arg("--state-dir")
        .arg(tmp("state"))
        .arg("--ui")
        .arg(ui)
        .env(EXIT_WITH_STDIN, "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut addr = None;
    let mut canvas = false;
    let mut said = String::new();
    while addr.is_none() || !canvas {
        let mut line = String::new();
        assert!(
            stderr.read_line(&mut line).unwrap() > 0,
            "PLC exited before it said where its API is:\n{said}"
        );
        said.push_str(&line);
        if let Some(rest) = line
            .strip_prefix("helmsman-plc: API on https://")
            .or_else(|| line.strip_prefix("helmsman-plc: API on http://"))
        {
            addr = rest.split('/').next().and_then(|a| a.parse().ok());
        }
        canvas |= line.starts_with("helmsman-plc: canvas on http");
    }
    std::thread::spawn(move || {
        let mut sink = Vec::new();
        let _ = stderr.read_to_end(&mut sink);
    });
    Plc {
        child,
        addr: addr.unwrap(),
    }
}

#[derive(Debug)]
struct Resp {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.split("\r\n").skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
    fn vary_has_encoding(&self) -> bool {
        self.head.split("\r\n").skip(1).any(|l| {
            l.split_once(':').is_some_and(|(k, v)| {
                k.eq_ignore_ascii_case("vary")
                    && v.split(',')
                        .any(|t| t.trim().eq_ignore_ascii_case("accept-encoding"))
            })
        })
    }
}

fn request(addr: SocketAddr, method: &str, path: &str, ae: Option<&str>) -> Resp {
    let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: box\r\n");
    if let Some(ae) = ae {
        raw += "Accept-Encoding: ";
        raw += ae;
        raw += "\r\n";
    }
    raw.push_str("\r\n");
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let end = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("no head in {:?}", String::from_utf8_lossy(&out)));
    let head = String::from_utf8_lossy(&out[..end]).into_owned();
    let status = head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
    Resp {
        status,
        head,
        body: out[end + 4..].to_vec(),
    }
}

fn get(addr: SocketAddr, name: &str, ae: Option<&str>) -> Resp {
    request(addr, "GET", &format!("/{name}"), ae)
}

fn assert_identity(r: &Resp, original: &[u8], what: &str) {
    assert_eq!(r.status, 200, "{what}: {}", r.head);
    assert_eq!(r.header("Content-Encoding"), None, "{what}: {}", r.head);
    assert_eq!(
        r.header("Content-Length"),
        Some(original.len().to_string().as_str()),
        "{what}"
    );
    assert!(r.body == original, "{what}: identity bytes differ");
    assert_eq!(r.header("Content-Type"), Some("application/wasm"), "{what}");
    assert_eq!(r.header("Cache-Control"), Some(IMMUTABLE), "{what}");
}

#[test]
fn brotli_is_preferred_and_arrives_whole_with_the_originals_headers() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    let on_disk = std::fs::read(d.ui.join(format!("{FULL_WASM}.br"))).unwrap();
    for ae in ["br, gzip", "gzip, deflate, br", "br;q=1.0, gzip;q=0.5", "*"] {
        let r = get(p.addr, FULL_WASM, Some(ae));
        assert_eq!(r.status, 200, "{ae}: {}", r.head);
        assert_eq!(r.header("Content-Encoding"), Some("br"), "{ae}: {}", r.head);
        assert_eq!(
            r.header("Content-Length"),
            Some(on_disk.len().to_string().as_str()),
            "{ae}: the length is the encoded one"
        );
        assert!(r.body == on_disk, "{ae}: the sibling's bytes, whole");
        assert!(r.vary_has_encoding(), "{ae}: {}", r.head);
        assert_eq!(r.header("Content-Type"), Some("application/wasm"), "{ae}");
        assert_eq!(r.header("Cache-Control"), Some(IMMUTABLE), "{ae}");
        assert!(r.body.len() < w.len());
    }
    if d.real_br {
        let r = get(p.addr, FULL_WASM, Some("br"));
        let plain = pipe("brotli", &["-d", "-c"], &r.body).expect("brotli -d");
        assert!(plain == w, "decoded brotli equals the original");
    }
}

#[test]
fn gzip_is_sent_when_it_is_what_the_client_allows() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in ["gzip", "gzip, deflate", "br;q=0, gzip", "GZIP"] {
        let r = get(p.addr, FULL_WASM, Some(ae));
        assert_eq!(r.status, 200, "{ae}: {}", r.head);
        assert_eq!(r.header("Content-Encoding"), Some("gzip"), "{ae}: {}", r.head);
        assert_eq!(
            r.header("Content-Length"),
            Some(r.body.len().to_string().as_str()),
            "{ae}"
        );
        assert!(r.body.len() < w.len(), "{ae}");
        assert!(r.vary_has_encoding(), "{ae}: {}", r.head);
        assert_eq!(r.header("Content-Type"), Some("application/wasm"), "{ae}");
        assert_eq!(r.header("Cache-Control"), Some(IMMUTABLE), "{ae}");
        let plain = pipe("gzip", &["-d", "-c"], &r.body).expect("gzip -d");
        assert!(plain == w, "{ae}: decoded bytes equal the original");
    }
}

#[test]
fn javascript_is_encoded_too_with_its_own_type() {
    let d = dist();
    let p = spawn(&d.ui);
    let r = get(p.addr, FULL_JS, Some("gzip"));
    assert_eq!(r.status, 200, "{}", r.head);
    assert_eq!(r.header("Content-Encoding"), Some("gzip"));
    assert_eq!(r.header("Content-Type"), Some("text/javascript; charset=utf-8"));
    assert_eq!(r.header("Cache-Control"), Some(IMMUTABLE));
    assert!(r.vary_has_encoding());
    let plain = pipe("gzip", &["-d", "-c"], &r.body).expect("gzip -d");
    assert!(plain == js_bytes());
}

#[test]
fn a_client_that_does_not_ask_gets_the_original_and_vary_says_why() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in [
        None,
        Some(""),
        Some("identity"),
        Some("deflate"),
        Some("gzip;q=0, br;q=0"),
        Some("gzip;q=0.0, br;q=0.0"),
        Some("*;q=0"),
        Some("gzip;Q=0, br;Q=0"),
        Some("gzip;Q=0.0, br;Q=0.0"),
        Some("gzip;q=abc, br;q=abc"),
        Some("gzip;q=, br;q="),
    ] {
        let r = get(p.addr, FULL_WASM, ae);
        assert_identity(&r, &w, &format!("{ae:?}"));
        assert!(
            r.vary_has_encoding(),
            "{ae:?}: identity answers vary too: {}",
            r.head
        );
    }
}

#[test]
fn only_the_encodings_a_sibling_exists_for_are_sent() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    let r = get(p.addr, GZ_ONLY, Some("br, gzip"));
    assert_eq!(r.header("Content-Encoding"), Some("gzip"), "{}", r.head);
    assert!(r.body.len() < w.len());
    let r = get(p.addr, GZ_ONLY, Some("br"));
    assert_identity(&r, &w, "br asked, only gzip exists");
    assert!(r.vary_has_encoding());
}

#[test]
fn a_sibling_that_is_not_smaller_is_ignored() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in ["br, gzip", "br", "gzip"] {
        let r = get(p.addr, BIG_SIB, Some(ae));
        assert_identity(&r, &w, ae);
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_sibling_is_ignored() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in ["gzip", "br, gzip"] {
        let r = get(p.addr, LINKED, Some(ae));
        assert_identity(&r, &w, ae);
    }
    let r = get(p.addr, &format!("{LINKED}.gz"), Some("gzip"));
    assert_eq!(r.status, 404, "{}", r.head);
}

#[test]
fn a_sibling_cannot_be_fetched_by_name() {
    let d = dist();
    let p = spawn(&d.ui);
    for name in [
        format!("{FULL_WASM}.gz"),
        format!("{FULL_WASM}.br"),
        format!("{FULL_JS}.gz"),
        format!("{FULL_JS}.br"),
        "index.html.gz".to_string(),
        "index.html.br".to_string(),
    ] {
        for ae in [None, Some("gzip, br")] {
            let r = get(p.addr, &name, ae);
            assert_eq!(r.status, 404, "{name} {ae:?}: {}", r.head);
            assert_eq!(r.header("Content-Encoding"), None, "{name}");
        }
    }
}

#[test]
fn without_siblings_nothing_varies_and_nothing_is_encoded() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in [None, Some("br, gzip")] {
        let r = get(p.addr, PLAIN, ae);
        assert_identity(&r, &w, &format!("{ae:?}"));
        assert!(!r.vary_has_encoding(), "{ae:?}: {}", r.head);
    }
}

#[test]
fn html_is_never_encoded_even_with_siblings_beside_it() {
    let d = dist();
    let p = spawn(&d.ui);
    for path in ["/", "/index.html"] {
        for ae in [Some("gzip, br"), Some("*"), None] {
            let r = request(p.addr, "GET", path, ae);
            assert_eq!(r.status, 200, "{path}: {}", r.head);
            assert_eq!(r.header("Content-Encoding"), None, "{path} {ae:?}: {}", r.head);
            assert_eq!(r.header("Content-Type"), Some("text/html; charset=utf-8"));
            assert_eq!(r.header("Cache-Control"), Some("no-cache"));
            assert!(
                r.header("Content-Security-Policy").is_some(),
                "{path}: the box still hashes it"
            );
            assert_eq!(String::from_utf8_lossy(&r.body), INDEX, "{path} {ae:?}");
        }
    }
}

/// The box serves UI files to GET only (tests/ui.rs); where HEAD is
/// answered 200 its headers are GET's, and where it is refused the
/// refusal says nothing about an encoding.
#[test]
fn head_is_either_refused_or_matches_get_headers() {
    let d = dist();
    let p = spawn(&d.ui);
    for ae in [Some("br, gzip"), Some("gzip"), None] {
        let g = get(p.addr, FULL_WASM, ae);
        let h = request(p.addr, "HEAD", &format!("/{FULL_WASM}"), ae);
        if h.status == 200 {
            assert!(h.body.is_empty(), "{ae:?}: HEAD has no body");
            for name in [
                "Content-Encoding",
                "Content-Length",
                "Content-Type",
                "Cache-Control",
            ] {
                assert_eq!(h.header(name), g.header(name), "{ae:?}: {name}");
            }
            assert_eq!(h.vary_has_encoding(), g.vary_has_encoding(), "{ae:?}");
        } else {
            assert_eq!(h.header("Content-Encoding"), None, "{ae:?}: {}", h.head);
        }
    }
}

#[test]
fn an_unreadable_weight_refuses_only_that_coding() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    let r = get(p.addr, FULL_WASM, Some("gzip;q=abc"));
    assert_identity(&r, &w, "gzip;q=abc");
    let r = get(p.addr, FULL_WASM, Some("br;q="));
    assert_identity(&r, &w, "br;q=");
    // The other coding, with a good weight, is still honoured.
    let r = get(p.addr, FULL_WASM, Some("br;q=, gzip"));
    assert_eq!(r.header("Content-Encoding"), Some("gzip"), "{}", r.head);
    let r = get(p.addr, FULL_WASM, Some("gzip;q=abc, br"));
    assert_eq!(r.header("Content-Encoding"), Some("br"), "{}", r.head);
    let r = get(p.addr, FULL_WASM, Some("br;Q=0, gzip"));
    assert_eq!(r.header("Content-Encoding"), Some("gzip"), "{}", r.head);
}

#[test]
fn a_half_written_tmp_sibling_is_never_served_or_used() {
    let d = dist();
    let p = spawn(&d.ui);
    let w = wasm_bytes();
    for ae in [None, Some("gzip, br"), Some("*")] {
        assert_identity(&get(p.addr, TMP_ONLY, ae), &w, &format!("{ae:?}"));
    }
    for name in [
        format!("{TMP_ONLY}.gz.tmp"),
        format!("{FULL_WASM}.gz.tmp"),
        format!("{FULL_WASM}.br.tmp"),
    ] {
        for ae in [None, Some("gzip, br")] {
            let r = get(p.addr, &name, ae);
            assert_eq!(r.status, 404, "{name} {ae:?}: {}", r.head);
            assert_eq!(r.header("Content-Encoding"), None, "{name}");
        }
    }
    // The real siblings still win beside the stray tmp files.
    let r = get(p.addr, FULL_WASM, Some("gzip"));
    assert_eq!(r.header("Content-Encoding"), Some("gzip"));
    assert_ne!(r.body, b"half-written");
}
