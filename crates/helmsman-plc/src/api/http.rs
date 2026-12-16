//! Just enough HTTP/1.1 for the box API, on `std::net`: one request per
//! connection (more only when the client asks with `Connection: keep-alive`:
//! [`IDLE`], [`MAX_REQUESTS`]), `Content-Length` bodies only, every size and every wait
//! bounded. Anything outside that subset is refused rather than guessed
//! at: this parser faces the LAN.
//!
//! - The request line is `METHOD SP /target SP HTTP/1.x`, the method upper
//!   case letters, the target visible ASCII.
//! - Header lines are `name: value` with a token name and visible-ASCII
//!   value; folded lines, bare CR or LF, duplicate `Content-Length` or
//!   `Authorization`, and any `Transfer-Encoding` are refused.
//! - The whole request (head and body) must arrive within
//!   [`Limits::deadline`] of the connection being accepted, however
//!   slowly it trickles in: a client sending one byte a second holds a
//!   worker for at most that long.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

/// How long a kept connection waits for its next request.
pub const IDLE: Duration = Duration::from_secs(10);

/// Most requests one connection serves before it is closed.
pub const MAX_REQUESTS: usize = 100;

/// Bounds on what one connection may cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Request line plus headers, bytes.
    pub head: usize,
    /// Body, bytes.
    pub body: usize,
    /// Body, bytes, for `POST /api/dropins` only: a PDF drop-in is up to
    /// the relay's 2 MiB per PDF ([`super::pdf::MAX_PDF`]).
    pub upload: usize,
    /// Headers, count.
    pub headers: usize,
    /// From accept to the last byte of the body.
    pub deadline: Duration,
    /// Connections served at once; the next gets a 503.
    pub workers: usize,
    /// Of those, event streams open at once.
    pub streams: usize,
    /// How long one write may block before the client is dropped (a client
    /// that stops reading an event stream, once the kernel's buffers for
    /// it are full).
    pub write_timeout: Duration,
    /// Longest an event stream stays open; the server then ends it and the
    /// browser's `EventSource` reconnects. Bounds what a client that never
    /// reads can hold however large the socket buffers are.
    pub stream_life: Duration,
    /// How long a client refused before its request was read to the end
    /// (too large, too slow) is still read from after the reply, so the
    /// reply reaches it ([`Conn::linger`]). It holds its worker that much
    /// longer than the deadline at most.
    pub linger: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            head: 16 * 1024,
            body: 1 << 20,
            upload: super::pdf::MAX_PDF,
            headers: 64,
            deadline: Duration::from_secs(5),
            workers: 32,
            streams: 8,
            write_timeout: Duration::from_secs(2),
            stream_life: Duration::from_secs(600),
            linger: Duration::from_millis(500),
        }
    }
}

/// A parsed request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The target before `?`, as sent (still percent-encoded).
    pub path: String,
    /// The path's segments after the leading `/`, percent-decoded.
    pub segments: Vec<String>,
    /// Query pairs, percent-decoded (`+` is not a space here).
    pub query: Vec<(String, String)>,
    /// The token of an `Authorization: Bearer` header.
    pub bearer: Option<String>,
    /// Whether any `Authorization` header was sent.
    pub authorization: bool,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    /// Who the bearer (or the session cookie) is when it is a login
    /// session rather than the box token: set by the API once the request
    /// is read, never by a client.
    pub session: Option<crate::policy::account::Principal>,
    /// Every [`SESSION_COOKIE`] value the `Cookie` headers carried, in
    /// the order sent (more than one is refused where it matters). The
    /// other cookies are dropped unread.
    pub cookies: Vec<String>,
    /// Whether [`Request::session`] came from the cookie: set by the API.
    pub by_cookie: bool,
    /// Every other header, its name lower case, in the order sent (never
    /// `Authorization` or `Cookie`, which are only ever
    /// [`Request::bearer`] and [`Request::cookies`]).
    pub headers: Vec<(String, String)>,
    /// Who made the call, for the audit log: `api` for a request off the
    /// socket, `mcp` for one the MCP route makes on a tool's behalf.
    pub source: &'static str,
    /// It came over TLS (the box's HTTPS, [`Conn::Tls`]): set by the API.
    pub tls: bool,
    /// The address the connection came from, and the box's own address it
    /// reached: set by the API for a request off the socket, `None` for
    /// one made in process (MCP). The open HMI ([`super::hmi`]) audits
    /// the first and pins a browser page's `Host` to the second.
    pub peer: Option<std::net::SocketAddr>,
    pub local: Option<std::net::SocketAddr>,
}

/// One accepted connection: plain TCP, or the box's HTTPS over it
/// ([`super::tls`]). Timeouts are the socket's either way.
pub enum Conn {
    Plain(TcpStream),
    #[cfg(feature = "https")]
    Tls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
}

impl Conn {
    /// The socket under it.
    #[must_use]
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            #[cfg(feature = "https")]
            Self::Tls(s) => &s.sock,
        }
    }

    /// Whether it is TLS with its handshake not done: nothing can be
    /// said to that client, not even an error.
    #[must_use]
    pub fn handshaking(&self) -> bool {
        match self {
            Self::Plain(_) => false,
            #[cfg(feature = "https")]
            Self::Tls(s) => s.conn.is_handshaking(),
        }
    }

    /// Whether it is TLS.
    #[must_use]
    pub const fn is_tls(&self) -> bool {
        !matches!(self, Self::Plain(_))
    }

    /// The socket's read timeout.
    ///
    /// # Errors
    /// The socket's.
    pub fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        self.tcp().set_read_timeout(d)
    }

    /// The socket's write timeout.
    ///
    /// # Errors
    /// The socket's.
    pub fn set_write_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        self.tcp().set_write_timeout(d)
    }

    /// Ends the sending side, then reads and drops what the client still
    /// sends until it closes or `limit` is up. For a reply sent before the
    /// request was read to its end: a socket closed with bytes unread, or
    /// sent bytes after it closed, answers with a reset, and a reset
    /// discards what the client had not read yet (always on Windows), the
    /// reply included.
    pub fn linger(&mut self, limit: Duration) {
        #[cfg(feature = "https")]
        if let Self::Tls(s) = self
            && !s.conn.is_handshaking()
        {
            s.conn.send_close_notify();
            while s.conn.wants_write() {
                if !matches!(s.conn.write_tls(&mut s.sock), Ok(n) if n > 0) {
                    break;
                }
            }
        }
        let mut sock = self.tcp();
        if sock.shutdown(Shutdown::Write).is_err() {
            return;
        }
        let end = Instant::now() + limit;
        let mut dropped = [0u8; 4096];
        while let Some(left) = end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        {
            if sock.set_read_timeout(Some(left)).is_err() {
                return;
            }
            match sock.read(&mut dropped) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return,
            }
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            #[cfg(feature = "https")]
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            #[cfg(feature = "https")]
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            #[cfg(feature = "https")]
            Self::Tls(s) => s.flush(),
        }
    }
}

#[cfg(feature = "https")]
impl Drop for Conn {
    /// Ends TLS properly (`close_notify`), within the write timeout, so a
    /// client can tell the end of a response from a cut connection.
    fn drop(&mut self) {
        if let Self::Tls(s) = self
            && !s.conn.is_handshaking()
        {
            s.conn.send_close_notify();
            while s.conn.wants_write() {
                if !matches!(s.conn.write_tls(&mut s.sock), Ok(n) if n > 0) {
                    break;
                }
            }
        }
    }
}

impl Request {
    /// The values of header `name` (lower case), in the order sent.
    pub fn header<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// The cookie a browser login sets: the session, `HttpOnly`, never seen by
/// the page's code.
pub const SESSION_COOKIE: &str = "helmsman_session";

/// The values of [`SESSION_COOKIE`] in one `Cookie` header
/// (`a=1; helmsman_session=...; b=2`).
fn session_cookies(value: &str) -> impl Iterator<Item = &str> {
    value.split(';').filter_map(|pair| {
        let (name, v) = pair.split_once('=')?;
        (name.trim() == SESSION_COOKIE).then(|| v.trim().trim_matches('"'))
    })
}

/// A request target split into its path (still percent-encoded), the
/// path's decoded segments and the decoded query pairs.
pub type Target = (String, Vec<String>, Vec<(String, String)>);

/// Splits and decodes a request target (`/a/b?k=v`).
///
/// # Errors
/// No leading `/`, a fragment, or bad percent-encoding.
pub fn target(target: &str) -> Result<Target, &'static str> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path.contains('#') || query.contains('#') {
        return Err("fragment in target");
    }
    let segments = path
        .strip_prefix('/')
        .ok_or("malformed target")?
        .split('/')
        .map(decode)
        .collect::<Result<Vec<_>, _>>()?;
    let query = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Ok((decode(k)?, decode(v)?))
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    Ok((path.to_string(), segments, query))
}

/// Why no request could be read: the status to answer with, or nothing
/// (the peer went away).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Status(u16, &'static str),
    Closed,
}

fn bad(why: &'static str) -> ReadError {
    ReadError::Status(400, why)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Reads into `buf` until `done(buf)` or the deadline.
fn fill(
    stream: &mut Conn,
    buf: &mut Vec<u8>,
    deadline: Instant,
    cap: usize,
    mut done: impl FnMut(&[u8]) -> bool,
) -> Result<(), ReadError> {
    let mut chunk = [0u8; 4096];
    while !done(buf) {
        if buf.len() > cap {
            return Err(ReadError::Status(431, "request too large"));
        }
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            return Err(ReadError::Status(408, "request took too long"));
        };
        stream
            .set_read_timeout(Some(left.min(Duration::from_millis(250))))
            .map_err(|_| ReadError::Closed)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(ReadError::Closed),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ReadError::Closed),
        }
    }
    Ok(())
}

const fn tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Percent-decodes one path segment or query part into UTF-8.
///
/// # Errors
/// A `%` not followed by two hex digits, or bytes that are not UTF-8.
pub fn decode(s: &str) -> Result<String, &'static str> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3).ok_or("bad percent-encoding")?;
            let hex = std::str::from_utf8(hex).map_err(|_| "bad percent-encoding")?;
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err("bad percent-encoding");
            }
            out.push(u8::from_str_radix(hex, 16).map_err(|_| "bad percent-encoding")?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "path is not UTF-8")
}

/// Parses the head (everything before the blank line): the request
/// without its body, and the body's length.
///
/// # Errors
/// The status and reason for anything outside the subset in the
/// [module docs](self).
pub fn parse_head(head: &[u8], limits: &Limits) -> Result<(Request, usize), ReadError> {
    let head = std::str::from_utf8(head).map_err(|_| bad("head is not ASCII"))?;
    let mut lines = head.split("\r\n");
    let line = lines.next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("malformed request line"));
    };
    if method.is_empty() || method.len() > 16 || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(bad("malformed method"));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ReadError::Status(505, "HTTP/1.0 or HTTP/1.1 only"));
    }
    if !target.starts_with('/') || target.len() > 2048 || !target.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("malformed target"));
    }
    let (path, segments, query) = self::target(target).map_err(bad)?;
    let mut req = Request {
        method: method.into(),
        path,
        segments,
        query,
        bearer: None,
        authorization: false,
        content_type: None,
        body: Vec::new(),
        session: None,
        cookies: Vec::new(),
        by_cookie: false,
        headers: Vec::new(),
        source: "api",
        tls: false,
        peer: None,
        local: None,
    };
    let mut length: Option<usize> = None;
    let mut count = 0;
    for line in lines {
        count += 1;
        if count > limits.headers {
            return Err(ReadError::Status(431, "too many headers"));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(bad("malformed header"));
        };
        if name.is_empty() || !name.bytes().all(tchar) {
            return Err(bad("malformed header name"));
        }
        if !value
            .bytes()
            .all(|b| b == b' ' || b == b'\t' || b.is_ascii_graphic())
        {
            return Err(bad("malformed header value"));
        }
        let value = value.trim_matches([' ', '\t']);
        match name.to_ascii_lowercase().as_str() {
            "content-length" => {
                if length.is_some()
                    || value.is_empty()
                    || value.len() > 10
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(bad("malformed Content-Length"));
                }
                length = Some(value.parse().map_err(|_| bad("malformed Content-Length"))?);
            }
            "transfer-encoding" => return Err(ReadError::Status(501, "Transfer-Encoding is not supported")),
            "authorization" => {
                if req.authorization {
                    return Err(bad("more than one Authorization header"));
                }
                req.authorization = true;
                req.bearer = value
                    .split_once(' ')
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
                    .map(|(_, t)| t.trim().to_string());
            }
            "content-type" => req.content_type = Some(value.to_ascii_lowercase()),
            "cookie" => req.cookies.extend(session_cookies(value).map(str::to_string)),
            other => req.headers.push((other.to_string(), value.to_string())),
        }
    }
    let length = length.unwrap_or(0);
    if length > body_cap(&req, limits) {
        return Err(ReadError::Status(
            413,
            if req.segments.get(1).is_some_and(|s| s == "projects") {
                "an upload is at most 2 MiB"
            } else if is_upload(&req) {
                "a drop-in is at most 2 MiB (a PDF; text 1 MiB, a photo 512 KiB)"
            } else {
                "body too large"
            },
        ));
    }
    Ok((req, length))
}

/// `POST /api/dropins`, and a project's `.zip` or one imported file
/// (`POST /api/projects/{p}/zip`, `.../import`): the routes whose body
/// may be [`Limits::upload`].
fn is_upload(req: &Request) -> bool {
    let s: Vec<&str> = req.segments.iter().map(String::as_str).collect();
    req.method == "POST"
        && matches!(
            s.as_slice(),
            ["api", "dropins"] | ["api", "projects", _, "zip" | "import"]
        )
}

/// The largest body `req` may carry.
fn body_cap(req: &Request, limits: &Limits) -> usize {
    if is_upload(req) {
        limits.upload.max(limits.body)
    } else {
        limits.body
    }
}

/// Reads one request from `stream`, within `limits`.
///
/// # Errors
/// See [`ReadError`].
pub fn read_request(stream: &mut Conn, limits: &Limits, accepted: Instant) -> Result<Request, ReadError> {
    read_next(stream, limits, accepted, &mut Vec::new()).map(|(req, _)| req)
}

/// Whether the connection may carry another request after this one: the
/// head says `HTTP/1.1` and `Connection: keep-alive` (and not `close`). A
/// client that does not ask (curl, scripts, a reader of the answer to
/// EOF) is answered and closed as ever.
fn head_keeps(head: &[u8]) -> bool {
    let Ok(head) = std::str::from_utf8(head) else {
        return false;
    };
    let mut lines = head.split("\r\n");
    if !lines.next().is_some_and(|l| l.ends_with(" HTTP/1.1")) {
        return false;
    }
    let tokens: Vec<&str> = lines
        .filter_map(|l| l.split_once(':'))
        .filter(|(n, _)| n.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(',').map(str::trim))
        .collect();
    tokens.iter().any(|t| t.eq_ignore_ascii_case("keep-alive"))
        && !tokens.iter().any(|t| t.eq_ignore_ascii_case("close"))
}

/// [`read_request`] on a connection that may carry more: `carry` holds
/// bytes already read past the last request (a pipelined next one) and
/// takes what this read goes past, so a request is never cut or misread.
/// Also says whether the client allows the connection to stay open.
///
/// The body is exactly `Content-Length` bytes (`Transfer-Encoding` is
/// refused in [`parse_head`]), so where one request ends is never a guess.
///
/// # Errors
/// See [`ReadError`]; after any, the connection is to be closed.
pub fn read_next(
    stream: &mut Conn,
    limits: &Limits,
    accepted: Instant,
    carry: &mut Vec<u8>,
) -> Result<(Request, bool), ReadError> {
    let deadline = accepted + limits.deadline;
    let mut buf = std::mem::take(carry);
    fill(stream, &mut buf, deadline, limits.head, |b| {
        find(b, b"\r\n\r\n").is_some()
    })?;
    let end = find(&buf, b"\r\n\r\n").unwrap_or(buf.len());
    if end > limits.head {
        return Err(ReadError::Status(431, "request head too large"));
    }
    let (mut req, length) = parse_head(&buf[..end], limits)?;
    let keeps = head_keeps(&buf[..end]);
    let mut body = buf.split_off(end + 4);
    fill(stream, &mut body, deadline, body_cap(&req, limits), |b| {
        b.len() >= length
    })?;
    *carry = body.split_off(length);
    req.body = body;
    Ok((req, keeps))
}

/// Waits up to `idle` for the first byte of the next request on a kept
/// connection (into `carry`). `false`: none came, or the client closed.
pub fn await_next(stream: &mut Conn, carry: &mut Vec<u8>, idle: Duration) -> bool {
    carry
        .is_empty()
        .then(|| {
            fill(stream, carry, Instant::now() + idle, usize::MAX, |b| {
                !b.is_empty()
            })
        })
        .is_none_or(|r| r.is_ok())
}

/// What to send back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    /// Extra headers. Values are built by the server from numbers and
    /// constants only; one carrying a control character is dropped.
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    #[must_use]
    pub fn json(status: u16, body: &serde_json::Value) -> Self {
        let mut body = serde_json::to_vec(body).unwrap_or_default();
        body.push(b'\n');
        Self {
            status,
            content_type: "application/json",
            headers: Vec::new(),
            body,
        }
    }

    #[must_use]
    pub fn error(status: u16, why: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": why }))
    }

    #[must_use]
    pub fn with(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }
}

#[must_use]
pub const fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        301 => "Moved Permanently",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        507 => "Insufficient Storage",
        _ => "Error",
    }
}

/// The fixed headers every response carries, the UI's files and the event
/// streams too: the security ones, and the build stamp
/// ([`crate::BUILD_HEADER`]) the canvas compares with its own.
pub const SECURITY: &str = concat!(
    "Connection: close\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n",
    "Referrer-Policy: no-referrer\r\nX-Helmsman-Build: ",
    env!("HELMSMAN_BUILD"),
    "\r\n"
);

/// Writes `r` with a `Content-Length`, within the stream's write timeout.
///
/// # Errors
/// The socket's.
pub fn respond(stream: &mut Conn, r: &Response) -> io::Result<()> {
    respond_keep(stream, r, false)
}

/// The fixed headers as [`SECURITY`], saying the connection stays open
/// for `idle` more when `keep`.
#[must_use]
pub fn security(keep: bool, idle: Duration) -> String {
    if keep {
        let rest = SECURITY.strip_prefix("Connection: close\r\n").unwrap_or(SECURITY);
        format!(
            "Connection: keep-alive\r\nKeep-Alive: timeout={}\r\n{rest}",
            idle.as_secs()
        )
    } else {
        SECURITY.to_string()
    }
}

/// [`respond`], leaving the connection open for the next request when
/// `keep` (see [`IDLE`]).
///
/// # Errors
/// The socket's.
pub fn respond_keep(stream: &mut Conn, r: &Response, keep: bool) -> io::Result<()> {
    respond_as(stream, r, keep, false)
}

/// [`respond_keep`]; for a `HEAD` (`head_only`) the headers, with the
/// length the body would have, and no body.
///
/// # Errors
/// The socket's.
pub fn respond_as(stream: &mut Conn, r: &Response, keep: bool, head_only: bool) -> io::Result<()> {
    let security = security(keep, IDLE);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{security}Cache-Control: no-store\r\n",
        r.status,
        reason(r.status),
        r.content_type,
        r.body.len()
    );
    for (name, value) in &r.headers {
        if value.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(&r.body)?;
    }
    stream.flush()
}

/// Starts an event stream (`text/event-stream`, no length, closed by
/// either side).
///
/// # Errors
/// The socket's.
pub fn start_stream(stream: &mut Conn) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{SECURITY}Cache-Control: no-store\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    stream.flush()
}
