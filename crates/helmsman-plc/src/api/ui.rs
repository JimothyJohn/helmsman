//! The canvas, served by the API from a directory (`--ui DIR`, what
//! `make canvas-web` builds: `index.html`, the wasm and its JS loader), so
//! any browser on the LAN is the HMI. Same origin as the API: no CORS.
//!
//! Only `GET` reaches here (anything else needs the token and finds no
//! route). Refused with 404, before the file system is asked anything:
//!
//! - a segment outside `[A-Za-z0-9._-]` (after percent-decoding: `%2e%2e`,
//!   `%2f`, `%5c`, `%00`, any non-ASCII such as fullwidth dots or overlong
//!   UTF-8, which the decoder already refuses), empty (`//`, a trailing
//!   `/`), starting with a dot (`..`, `.env`), longer than
//!   [`MAX_SEGMENT`], or more than [`MAX_DEPTH`] of them;
//! - a file type not in [`content_type`]'s list.
//!
//! What passes is joined under the directory and resolved; it is served
//! only if resolving changed nothing (no symlink below the directory, no
//! case-folding match for a differently spelled name) and it is a regular
//! file of at most [`MAX_FILE`] bytes. Files are streamed in chunks, each write within
//! the API's write timeout and the whole file within [`SEND_DEADLINE`].
//!
//! Caching: a file whose name carries trunk's content hash
//! (`helmsman-canvas-0123456789abcdef_bg.wasm`) never changes, so it is
//! cached for a year; everything else (`index.html`) is revalidated on
//! every load, so a redeploy shows up on the next reload. HTML gets a
//! content security policy allowing only this origin, wasm, and the
//! page's own inline scripts by hash.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};

use super::http::{Conn, Response};

/// Longest path segment, bytes.
pub const MAX_SEGMENT: usize = 128;
/// Most path segments.
pub const MAX_DEPTH: usize = 8;
/// Largest file served, bytes.
pub const MAX_FILE: u64 = 64 << 20;
/// Largest HTML file, bytes (it is read whole to hash its scripts).
const MAX_HTML: u64 = 1 << 20;
/// Longest one file may take to send.
pub const SEND_DEADLINE: Duration = Duration::from_secs(120);

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const REVALIDATE: &str = "no-cache";

/// The UI directory.
#[derive(Debug, Clone)]
pub struct Ui {
    root: PathBuf,
    /// The Skipper this box programs (`--node`): its page watches it.
    node: Option<String>,
}

/// A file ready to send.
#[derive(Debug)]
pub struct Asset {
    file: File,
    /// Bytes.
    pub len: u64,
    pub content_type: &'static str,
    pub cache: &'static str,
    /// `Content-Security-Policy`, for HTML.
    pub csp: Option<String>,
    /// Already read (HTML): sent instead of the file.
    body: Option<Vec<u8>>,
    /// `Content-Encoding` of the file sent: a precompressed sibling.
    pub encoding: Option<&'static str>,
    /// A precompressed sibling exists, so the answer depends on the
    /// request's `Accept-Encoding` (`Vary`).
    pub vary: bool,
}

impl Ui {
    /// `dir`, which must be a directory holding `index.html`.
    ///
    /// # Errors
    /// `dir` does not resolve, is not a directory, or has no `index.html`.
    pub fn open(dir: &Path) -> io::Result<Self> {
        let root = dir.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a directory"));
        }
        if !root.join("index.html").is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no index.html in it (build it with `make canvas-web`)",
            ));
        }
        Ok(Self { root, node: None })
    }

    /// The node this box programs (an origin, [`node_origin`]): its page
    /// carries it as `<meta name="helmsman-node">` and watches that node
    /// as `?box=` would, and may fetch from it.
    #[must_use]
    pub fn with_node(mut self, origin: String) -> Self {
        self.node = Some(origin);
        self
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file `segments` (the request path's, percent-decoded) names;
    /// `/` is `index.html`.
    ///
    /// # Errors
    /// The response to send instead: 404 for anything refused or missing
    /// (one answer, so a probe learns nothing about what exists), 500 if a
    /// file that exists cannot be read.
    pub fn resolve(&self, segments: &[String]) -> Result<Asset, Response> {
        self.resolve_for(segments, None)
    }

    /// [`Ui::resolve`] for a client that sent `accept_encoding`: a file
    /// with a `.br` or `.gz` sibling (`scripts/precompress-dist.sh`) is
    /// answered with the best one the header allows, when it is smaller
    /// than the file; otherwise with the file itself.
    ///
    /// # Errors
    /// As [`Ui::resolve`].
    pub fn resolve_for(&self, segments: &[String], accept_encoding: Option<&str>) -> Result<Asset, Response> {
        let index = [String::from("index.html")];
        let segments = if segments == [""] { &index[..] } else { segments };
        if segments.len() > MAX_DEPTH || !segments.iter().all(|s| safe_segment(s)) {
            return Err(not_found());
        }
        let name = segments.last().map_or("", String::as_str);
        let Some(content_type) = content_type(name) else {
            return Err(not_found());
        };
        let mut path = self.root.clone();
        path.extend(segments);
        let Ok(real) = path.canonicalize() else {
            return Err(not_found());
        };
        // Exactly the path asked for: no symlink anywhere below the root,
        // and no case-folding file system matching a differently spelled name.
        if real != path {
            return Err(not_found());
        }
        let Ok(file) = File::open(&real) else {
            return Err(not_found());
        };
        let meta = file.metadata().map_err(|_| not_found())?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return Err(not_found());
        }
        let html = content_type.starts_with("text/html");
        let mut asset = Asset {
            file,
            len: meta.len(),
            content_type,
            cache: if hashed(name) { IMMUTABLE } else { REVALIDATE },
            csp: None,
            body: None,
            encoding: None,
            vary: false,
        };
        if !html {
            let wants = accepted_encodings(accept_encoding);
            for (coding, ext) in [("br", ".br"), ("gzip", ".gz")] {
                let Some(sibling) = sibling(&real, ext, asset.len) else {
                    continue;
                };
                asset.vary = true;
                if asset.encoding.is_none() && wants.contains(&coding) {
                    asset.file = sibling.0;
                    asset.len = sibling.1;
                    asset.encoding = Some(coding);
                }
            }
        }
        if html {
            if asset.len > MAX_HTML {
                return Err(not_found());
            }
            let mut body = Vec::new();
            if (&asset.file).take(MAX_HTML).read_to_end(&mut body).is_err() {
                return Err(Response::error(500, "cannot read the UI"));
            }
            if let Some(node) = &self.node {
                body = with_node_meta(&body, node);
            }
            asset.len = body.len() as u64;
            asset.csp = Some(csp(&String::from_utf8_lossy(&body)));
            asset.body = Some(body);
            if self.node.is_some() {
                asset.allow_peers();
            }
        }
        Ok(asset)
    }
}

/// The content codings `header` (an `Accept-Encoding` value) allows that
/// this server can send, `br` and `gzip`, with `q=0` refusing one and
/// `*` allowing both.
fn accepted_encodings(header: Option<&str>) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut refused = Vec::new();
    let mut star = false;
    for part in header.unwrap_or("").split(',') {
        let mut it = part.split(';');
        let name = it.next().unwrap_or("").trim().to_ascii_lowercase();
        // `q` in any case; a weight that does not read refuses the coding
        // (never sends what a client may have turned down).
        let q = it
            .map(str::trim)
            .find(|p| p.len() >= 2 && p[..2].eq_ignore_ascii_case("q="))
            .map_or(1.0, |q| q[2..].trim().parse::<f32>().unwrap_or(0.0));
        let on = q > 0.0;
        match name.as_str() {
            "br" | "gzip" | "x-gzip" | "*" => {
                let coding = if name == "br" { "br" } else { "gzip" };
                if name == "*" {
                    star = on;
                } else if on {
                    out.push(coding);
                } else {
                    refused.push(coding);
                }
            }
            _ => {}
        }
    }
    if star {
        for c in ["br", "gzip"] {
            if !refused.contains(&c) && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// `real` with `ext` appended, opened, if it is a plain file no larger
/// than the file `len` it compresses: its handle and length. Hashed
/// names change with the content, so a build's siblings are never stale
/// for the file beside them.
fn sibling(real: &Path, ext: &str, len: u64) -> Option<(File, u64)> {
    let mut name = real.as_os_str().to_owned();
    name.push(ext);
    let path = PathBuf::from(name);
    let file = File::open(&path).ok()?;
    let m = file.metadata().ok()?;
    // No symlink: the sibling is the file named, as the file itself is.
    (m.is_file() && m.len() > 0 && m.len() < len && path.canonicalize().ok()? == path)
        .then_some((file, m.len()))
}

impl Asset {
    /// Lets an HTML page also fetch from other boxes over `http:` (the
    /// site view reads each peer's `GET /api/site`, which is the only
    /// route that answers another origin). Scripts stay this origin's and
    /// the page's own by hash; nothing else changes.
    pub fn allow_peers(&mut self) {
        if let Some(c) = &mut self.csp {
            *c = c.replacen(CONNECT_SELF, "connect-src 'self' http:;", 1);
        }
    }
}

/// `origin` if it is one an operator may name with `--node`: `http://` or
/// `https://`, a host of letters, digits, `.` and `-` (or an IPv4
/// address), an optional port, nothing after it but one `/`. Nothing in it
/// can leave the attribute it is written into.
#[must_use]
pub fn node_origin(origin: &str) -> Option<String> {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.parse::<u16>().is_ok_and(|n| n > 0));
    (host_ok && port_ok).then(|| origin.trim_end_matches('/').to_string())
}

/// `html` with `<meta name="helmsman-node" content="ORIGIN">` right after
/// its `<head>` (at the start when it has none). `origin` is a checked
/// [`node_origin`].
fn with_node_meta(html: &[u8], origin: &str) -> Vec<u8> {
    let meta = format!(r#"<meta name="helmsman-node" content="{origin}">"#);
    let text = String::from_utf8_lossy(html);
    let at = text.find("<head>").map_or(0, |i| i + "<head>".len());
    let mut out = String::with_capacity(text.len() + meta.len());
    out.push_str(&text[..at]);
    out.push_str(&meta);
    out.push_str(&text[at..]);
    out.into_bytes()
}

/// The connect directive of [`csp`].
const CONNECT_SELF: &str = "connect-src 'self';";

fn not_found() -> Response {
    Response::error(404, "no such resource")
}

/// A segment that can only name an entry of the directory it is in.
#[must_use]
pub fn safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SEGMENT
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The content type served for a file name; `None`: not served.
#[must_use]
pub fn content_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1;
    Some(match ext {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

/// Whether `name` carries trunk's content hash: `-` and 16 hex digits
/// right after the stem (`app-0123456789abcdef.js`,
/// `app-0123456789abcdef_bg.wasm`).
#[must_use]
pub fn hashed(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    stem.rsplit_once('-')
        .is_some_and(|(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The policy for an HTML page: this origin only, wasm allowed, and each
/// inline `<script>` of `html` by its SHA-256.
#[must_use]
pub fn csp(html: &str) -> String {
    let mut scripts = String::from("'self' 'wasm-unsafe-eval'");
    for body in inline_scripts(html) {
        scripts.push_str(" 'sha256-");
        scripts.push_str(&base64(&Sha256::digest(body.as_bytes())));
        scripts.push('\'');
    }
    format!(
        "default-src 'none'; script-src {scripts}; connect-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

/// The text of each `<script>` without a `src`.
fn inline_scripts(html: &str) -> Vec<&str> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = lower[at..].find("<script").map(|k| k + at) {
        let Some(tag_end) = lower[open..].find('>').map(|k| k + open) else {
            break;
        };
        let Some(close) = lower[tag_end..].find("</script").map(|k| k + tag_end) else {
            break;
        };
        let tag = &lower[open..tag_end];
        if !tag.contains(" src=") && !tag.contains("\tsrc=") && !tag.contains("\nsrc=") {
            out.push(&html[tag_end + 1..close]);
        }
        at = close;
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (k, &b)| n | (u32::from(b) << (16 - 8 * k)));
        for k in 0..4 {
            if k <= c.len() {
                out.push(char::from(A[(n >> (18 - 6 * k)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Sends `asset`: the head, then the file in chunks, giving up when a
/// write stalls past the stream's write timeout or the whole send passes
/// [`SEND_DEADLINE`].
///
/// # Errors
/// The socket's or the file's, or `TimedOut` past the deadline.
pub fn send(stream: &mut Conn, asset: Asset) -> io::Result<()> {
    send_keep(stream, asset, false)
}

/// [`send`], leaving the connection open for the next request when `keep`.
///
/// # Errors
/// As [`send`].
pub fn send_keep(stream: &mut Conn, mut asset: Asset, keep: bool) -> io::Result<()> {
    let security = super::http::security(keep, super::http::IDLE);
    let started = Instant::now();
    let csp = asset
        .csp
        .as_deref()
        .map_or(String::new(), |c| format!("Content-Security-Policy: {c}\r\n"));
    let encoding = asset
        .encoding
        .map_or(String::new(), |e| format!("Content-Encoding: {e}\r\n"));
    let vary = if asset.vary {
        "Vary: Accept-Encoding\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\n{encoding}{vary}{csp}{security}\r\n",
        asset.content_type, asset.len, asset.cache
    );
    stream.write_all(head.as_bytes())?;
    if let Some(body) = asset.body.take() {
        stream.write_all(&body)?;
        return stream.flush();
    }
    let mut left = asset.len;
    let mut chunk = vec![0u8; 64 * 1024];
    while left > 0 {
        if started.elapsed() > SEND_DEADLINE {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let want = usize::try_from(left.min(chunk.len() as u64)).unwrap_or(chunk.len());
        let n = asset.file.read(&mut chunk[..want])?;
        if n == 0 {
            // Shrank while being sent: the length promised cannot be kept.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        stream.write_all(&chunk[..n])?;
        left -= n as u64;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_rfc_vectors() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (raw, enc) in cases {
            assert_eq!(base64(raw.as_bytes()), enc, "{raw:?}");
        }
    }

    #[test]
    fn inline_scripts_are_hashed_and_external_ones_are_not() {
        let html = "<html><SCRIPT type=\"module\">import init from '/a.js';init();</SCRIPT>\
                    <script src=\"/b.js\"></script><script>x()</script></html>";
        assert_eq!(inline_scripts(html), ["import init from '/a.js';init();", "x()"]);
        // echo -n 'x()' | openssl dgst -sha256 -binary | base64
        assert!(
            csp(html).contains("'sha256-D6IGS8VMvCoyaR/l0h9tERrBTATY01CoPS7l6xDv0kI='"),
            "{}",
            csp(html)
        );
        assert!(
            csp("<p>no scripts</p>").starts_with("default-src 'none'; script-src 'self' 'wasm-unsafe-eval';")
        );
    }

    #[test]
    fn trunk_hashed_names_are_immutable_and_the_rest_revalidate() {
        assert!(hashed("helmsman-canvas-0123456789abcdef_bg.wasm"));
        assert!(hashed("helmsman-canvas-0123456789abcdef.js"));
        assert!(!hashed("index.html"));
        assert!(!hashed("helmsman-canvas.js"));
        assert!(!hashed("app-0123456789abcdeg.js"));
        assert!(!hashed("app-0123456789abcdef0.js"));
    }

    /// Nick 2026-11-24 ("the box knows its Skipper"): `--node` takes an
    /// origin and nothing that could leave the meta tag's attribute.
    #[test]
    fn a_node_is_an_origin_and_nothing_else() {
        for ok in [
            "http://192.168.33.56:8080",
            "http://192.168.33.56:8080/",
            "https://skipper-1.lan",
            "http://a-b.c:1",
        ] {
            assert_eq!(node_origin(ok).as_deref(), Some(ok.trim_end_matches('/')), "{ok}");
        }
        for bad in [
            "",
            "192.168.33.56:8080",
            "javascript:alert(1)",
            "ftp://h",
            "http://",
            "http://h:0",
            "http://h:99999",
            "http://h:",
            "http://h/path",
            "http://h:80/x",
            "http://h\"><script>x()</script>",
            "http://h onload=x",
            "http://user@h",
        ] {
            assert_eq!(node_origin(bad), None, "{bad:?}");
        }
    }

    /// The page a box with `--node` serves names the node in a meta tag in
    /// its head, may fetch from other origins, and keeps its scripts'
    /// hashes (the tag adds no script).
    #[test]
    fn a_box_with_a_node_writes_it_into_its_page() {
        let dir = std::env::temp_dir().join(format!("helmsman-ui-node-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let html = "<html><head><title>t</title></head><body><script>x()</script></body></html>";
        std::fs::write(dir.join("index.html"), html).unwrap();
        let plain = Ui::open(&dir).unwrap();
        let a = plain.resolve(&[String::new()]).unwrap();
        let body = String::from_utf8(a.body.clone().unwrap()).unwrap();
        assert!(!body.contains("helmsman-node"), "no --node, no tag");
        assert!(a.csp.as_deref().unwrap().contains("connect-src 'self';"));
        let ui = Ui::open(&dir)
            .unwrap()
            .with_node("http://192.168.33.56:8080".into());
        let a = ui.resolve(&[String::new()]).unwrap();
        let body = String::from_utf8(a.body.clone().unwrap()).unwrap();
        assert!(
            body.starts_with(
                r#"<html><head><meta name="helmsman-node" content="http://192.168.33.56:8080"><title>"#
            ),
            "{body}"
        );
        assert_eq!(a.len, body.len() as u64);
        let csp = a.csp.as_deref().unwrap();
        assert!(csp.contains("connect-src 'self' http:;"), "{csp}");
        assert!(
            csp.contains("'sha256-D6IGS8VMvCoyaR/l0h9tERrBTATY01CoPS7l6xDv0kI='"),
            "{csp}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
