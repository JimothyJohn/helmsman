//! The browser transport for [`crate::remote`]: `fetch` for one-off
//! reads, `EventSource` for the streams. Callbacks only push
//! [`Msg`]s into an inbox and wake egui; all decisions are
//! [`crate::remote::BoxState`]'s.
//!
//! A stream that errors is closed at once and reported as
//! [`Msg::Failed`]: the browser's own retry is switched off so the
//! canvas's backoff (and its "reconnecting" / "unreachable" status) is the
//! only one.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use eframe::wasm_bindgen::closure::Closure;
use eframe::wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::box_projects::{PCall, PReq};
use crate::claude::{Incoming, PROXY_HEALTH, PROXY_HELLO, Request as ClaudeRequest};
use crate::remote::{Cmd, Gets, Inbox, Msg, Stream};
use crate::review::{Answer, Call, Request as ReviewRequest};

/// Longest a read of the box may take before it is given up as failed, s.
const GET_TIMEOUT_S: i32 = 15;

thread_local! {
    /// The origin the box calls go to instead of the page's own
    /// ([`set_base`]); `None` is the served-by-a-box case.
    static BASE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The bearer token every call to [`BASE`] carries ([`set_token`];
    /// card canvas-node-token); `None` sends none.
    static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The box this page watches, in words: the `?box=` origin, else this
/// page's own host and port.
#[must_use]
pub fn box_address() -> String {
    BASE.with(|b| b.borrow().clone())
        .or_else(|| web_sys::window().and_then(|w| w.location().host().ok()))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "this address".into())
}

/// Sends `token` as `Authorization: Bearer` on every call to the base
/// origin from now on (`None`: none). The node answers a preflight for
/// it; a box does not, so this is for a node today.
pub fn set_token(token: Option<&str>) {
    TOKEN.with(|t| *t.borrow_mut() = token.map(str::to_string));
}

/// The token this browser kept for `origin`, if the person asked it to.
#[must_use]
pub fn remembered_token(origin: &str) -> Option<String> {
    local_storage()?
        .get_item(&crate::node_token::slot(origin))
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
}

/// Keeps `token` for `origin` in this browser (`localStorage`: it never
/// reaches the URL or another origin's page).
pub fn remember_token(origin: &str, token: &str) {
    if let Some(s) = local_storage() {
        let _ = s.set_item(&crate::node_token::slot(origin), token);
    }
}

/// Drops the token kept for `origin`.
pub fn forget_token(origin: &str) {
    if let Some(s) = local_storage() {
        let _ = s.remove_item(&crate::node_token::slot(origin));
    }
}

/// Sends every box read and stream to `origin` (`?box=ORIGIN`, see
/// [`crate::app::box_origin`]). The node and the box answer those with
/// `Access-Control-Allow-Origin: *`, and a read carries no credentials,
/// so the browser allows them from any page.
pub fn set_base(origin: &str) {
    BASE.with(|b| *b.borrow_mut() = Some(origin.trim_end_matches('/').to_string()));
}

/// Whether `url` goes to the base origin ([`set_base`]).
fn is_remote(url: &str) -> bool {
    BASE.with(|b| {
        b.borrow()
            .as_ref()
            .is_some_and(|base| url.starts_with(base.as_str()))
    })
}

/// `url` on the base origin, when one is set; `url` itself otherwise.
fn absolute(url: &str) -> String {
    BASE.with(|b| match &*b.borrow() {
        Some(base) if url.starts_with('/') => format!("{base}{url}"),
        _ => url.to_string(),
    })
}

/// The node this page watches: its `?box=ORIGIN`, else the one the box
/// that served it names (`--node`, a `<meta name="helmsman-node">` in its
/// head; Nick, 2026-11-24: "the box knows its Skipper"), so the plain
/// address watches it. Both pass the same check.
#[must_use]
pub fn box_origin() -> Option<String> {
    let query = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    crate::app::box_origin(&query).or_else(|| {
        let content = web_sys::window()?
            .document()?
            .query_selector("meta[name=helmsman-node]")
            .ok()??
            .get_attribute("content")?;
        crate::app::box_origin(&format!("?box={content}"))
    })
}

/// An open `EventSource` and the callbacks it holds; closed when dropped.
struct Source {
    es: web_sys::EventSource,
    events: &'static [&'static str],
    on_open: Closure<dyn FnMut(web_sys::Event)>,
    on_error: Closure<dyn FnMut(web_sys::Event)>,
    on_event: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.es.close();
        self.es.set_onopen(None);
        self.es.set_onerror(None);
        for event in self.events {
            let _ = self
                .es
                .remove_event_listener_with_callback(event, self.on_event.as_ref().unchecked_ref());
        }
        // Keep the closures alive until here: `close` stops further calls.
        let _ = (&self.on_open, &self.on_error);
    }
}

#[derive(Default)]
pub struct Driver {
    inbox: Rc<RefCell<Inbox>>,
    gets: Rc<RefCell<Gets>>,
    values: Option<Source>,
    trace: Option<Source>,
    traces: Option<Source>,
}

impl Driver {
    /// What arrived since the last call.
    pub fn drain(&mut self) -> Vec<Msg> {
        self.inbox.borrow_mut().take()
    }

    pub fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        match cmd {
            Cmd::Get(what, url) => {
                let (inbox, gets, ctx) = (Rc::clone(&self.inbox), Rc::clone(&self.gets), ctx.clone());
                let n = gets.borrow_mut().issue(&what);
                let url = absolute(&url);
                wasm_bindgen_futures::spawn_local(async move {
                    let (build, r) = get(&url).await;
                    // A slow, old answer must not overwrite a newer one.
                    if !gets.borrow_mut().accept(&what, n) {
                        inbox.borrow_mut().push(Msg::Stale(what));
                        ctx.request_repaint();
                        return;
                    }
                    let mut inbox = inbox.borrow_mut();
                    if let Some(b) = build {
                        inbox.push(Msg::Build(b));
                    }
                    inbox.push(Msg::Got(what, r));
                    ctx.request_repaint();
                });
            }
            Cmd::Listen(stream, url) => {
                let source = self.listen(stream, &absolute(&url), ctx);
                if source.is_none() {
                    self.inbox.borrow_mut().push(Msg::Failed(stream));
                }
                *self.slot(stream) = source;
            }
            Cmd::Close(stream) => *self.slot(stream) = None,
        }
    }

    fn slot(&mut self, stream: Stream) -> &mut Option<Source> {
        match stream {
            Stream::Values => &mut self.values,
            Stream::Trace => &mut self.trace,
            Stream::Traces => &mut self.traces,
        }
    }

    fn listen(&mut self, stream: Stream, url: &str, ctx: &egui::Context) -> Option<Source> {
        // The old one first, so its late callbacks cannot follow the new one's.
        *self.slot(stream) = None;
        let es = web_sys::EventSource::new(url).ok()?;
        let push = {
            let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
            move |m: Msg| {
                inbox.borrow_mut().push(m);
                ctx.request_repaint();
            }
        };
        let on_open = {
            let push = push.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_| push(Msg::Opened(stream)))
        };
        let on_error = {
            let (push, es) = (push.clone(), es.clone());
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                es.close();
                push(Msg::Failed(stream));
            })
        };
        let events = stream.events();
        let on_event = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
            if let Some(data) = e.data().as_string() {
                push(Msg::Event(stream, e.type_(), data));
            }
        });
        es.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        es.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        for event in events {
            es.add_event_listener_with_callback(event, on_event.as_ref().unchecked_ref())
                .ok()?;
        }
        Some(Source {
            es,
            events,
            on_open,
            on_error,
            on_event,
        })
    }
}

/// Reloads the page: the box's own canvas, after a different-build banner.
pub fn reload() {
    if let Some(w) = web_sys::window() {
        let _ = w.location().reload();
    }
}

fn text(e: &JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

/// `GET url` (same origin): the box's build stamp if the reply named one
/// (card build-match), and the body of a 2xx, or why not.
async fn get(url: &str) -> (Option<String>, Result<String, String>) {
    let mut build = None;
    let r = get_body(url, &mut build).await;
    (build, r)
}

async fn get_body(url: &str, build: &mut Option<String>) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let (init, headers) = init("GET", url)?;
    init.set_headers(&headers);
    // A reply that never comes would leave its read "asked" for ever.
    let controller = web_sys::AbortController::new().map_err(|e| text(&e))?;
    init.set_signal(Some(&controller.signal()));
    let abort = Closure::once_into_js(move || controller.abort());
    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(abort.unchecked_ref(), GET_TIMEOUT_S * 1000)
        .map_err(|e| text(&e))?;
    let request = web_sys::Request::new_with_str_and_init(url, &init).map_err(|e| text(&e))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    *build = resp.headers().get(crate::stamp::HEADER).ok().flatten();
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body = JsFuture::from(resp.text().map_err(|e| text(&e))?)
        .await
        .map_err(|e| text(&e))?;
    body.as_string().ok_or_else(|| "not text".into())
}

/// Whether this page runs the simulation rather than watching the box
/// that served it ([`crate::app::wants_sim`] on the page's query string
/// and its canvas element's `data-mode`).
#[must_use]
pub fn wants_sim() -> bool {
    let window = web_sys::window();
    let query = window
        .as_ref()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    let mode = window
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("canvas"))
        .and_then(|e| e.get_attribute("data-mode"));
    crate::app::wants_sim(&query, mode.as_deref())
}

/// Whether this page opens on the Monitor ([`crate::app::wants_monitor`]
/// on its query string: `?monitor`, or the old `?andon`).
#[must_use]
pub fn wants_monitor() -> bool {
    let query = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    crate::app::wants_monitor(&query)
}

/// Whether this page starts the guided tour ([`crate::app::wants_tour`]
/// on its query string: `?tour`).
#[must_use]
pub fn wants_tour() -> bool {
    let query = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    crate::app::wants_tour(&query)
}

/// The playground's link to Claude: one answer at a time, abortable.
/// Callbacks only push [`Incoming`]s; [`crate::claude::Chat`] decides.
#[derive(Default)]
pub struct ClaudeLink {
    inbox: Rc<RefCell<Vec<Incoming>>>,
    abort: Option<web_sys::AbortController>,
}

impl ClaudeLink {
    pub fn drain(&mut self) -> Vec<Incoming> {
        std::mem::take(&mut *self.inbox.borrow_mut())
    }

    /// Asks the page's origin whether the local proxy is there; only a
    /// page served from this machine can have one (a public host is not
    /// even asked).
    pub fn check_proxy(&mut self, ctx: &egui::Context) {
        let local = web_sys::window()
            .and_then(|w| w.location().hostname().ok())
            .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "[::1]"));
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let yes = local && get(PROXY_HEALTH).await.1.is_ok_and(|b| b.trim() == PROXY_HELLO);
            inbox.borrow_mut().push(Incoming::Proxy(yes));
            ctx.request_repaint();
        });
    }

    /// Asks the free chat at `base` whether it is open.
    pub fn check_free(&mut self, base: &str, ctx: &egui::Context) {
        let url = format!("{base}/demo/v1/status");
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let (state, takes) = match plain("GET", &url, None).await {
                Ok(body) => (
                    crate::claude::Free::from_status(&body),
                    crate::claude::Takes::from_status(&body),
                ),
                Err(_) => (crate::claude::Free::Unreachable, crate::claude::Takes::default()),
            };
            let mut inbox = inbox.borrow_mut();
            inbox.push(Incoming::Takes(takes));
            inbox.push(Incoming::Free(state));
            drop(inbox);
            ctx.request_repaint();
        });
    }

    /// Asks the design entry at `base` for its status; the body goes to
    /// the page as it is (empty when it could not be asked).
    pub fn check_design(&mut self, base: &str, ctx: &egui::Context) {
        let url = format!("{base}/demo/v1/status");
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let body = plain("GET", &url, None).await.unwrap_or_default();
            inbox.borrow_mut().push(Incoming::DesignStatus(body));
            ctx.request_repaint();
        });
    }

    /// Stops the answer in flight.
    pub fn abort(&mut self) {
        if let Some(a) = self.abort.take() {
            a.abort();
        }
    }

    /// Sends `req` and streams its answer back as `seq`.
    pub fn send(&mut self, seq: u64, req: ClaudeRequest, ctx: &egui::Context) {
        self.abort();
        let controller = web_sys::AbortController::new().ok();
        let signal = controller.as_ref().map(web_sys::AbortController::signal);
        self.abort = controller;
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let push = |m: Incoming| {
                inbox.borrow_mut().push(m);
                ctx.request_repaint();
            };
            if let Err(why) = claude(seq, &req, signal.as_ref(), &push).await {
                push(Incoming::Unreachable { seq, why });
            }
        });
    }
}

/// Sends `req` and expects nothing back (the free chat's survey answer).
pub fn post_and_forget(req: ClaudeRequest) {
    wasm_bindgen_futures::spawn_local(async move {
        let _ = plain("POST", &req.url, Some(&req.body)).await;
    });
}

/// A request to another origin (the free chat) that carries nothing of this
/// page's: no cookies, no box token, a JSON body or none. The body of a
/// 2xx, or why not.
async fn plain(method: &str, url: &str, body: Option<&str>) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    if let Some(b) = body {
        let headers = web_sys::Headers::new().map_err(|e| text(&e))?;
        headers
            .set("content-type", "application/json")
            .map_err(|e| text(&e))?;
        init.set_headers(&headers);
        init.set_body(&JsValue::from_str(b));
    }
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let text_ = JsFuture::from(resp.text().map_err(|e| text(&e))?)
        .await
        .map_err(|e| text(&e))?;
    text_.as_string().ok_or_else(|| "not text".into())
}

/// `POST` the Messages API request; the key (direct route) only ever in
/// its `x-api-key` header, to [`crate::claude::ANTHROPIC_URL`]. Errors
/// carry the browser's words, never a header.
async fn claude(
    seq: u64,
    req: &ClaudeRequest,
    signal: Option<&web_sys::AbortSignal>,
    push: &dyn Fn(Incoming),
) -> Result<(), String> {
    use web_sys::js_sys::{Reflect, Uint8Array};

    let window = web_sys::window().ok_or("no window")?;
    let headers = web_sys::Headers::new().map_err(|e| text(&e))?;
    for (n, v) in req.headers() {
        headers.set(n, v).map_err(|_| format!("bad header {n}"))?;
    }
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&req.body));
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_signal(signal);
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&req.url, &init))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    if resp.status() != 200 {
        let b = JsFuture::from(resp.text().map_err(|e| text(&e))?)
            .await
            .map_err(|e| text(&e))?;
        let mut body = b.as_string().unwrap_or_default();
        crate::claude::truncate_at_boundary(&mut body, crate::claude::MAX_ANSWER);
        push(Incoming::Status {
            seq,
            status: resp.status(),
            body,
        });
        return Ok(());
    }
    let stream = resp.body().ok_or("no body")?;
    let reader: web_sys::ReadableStreamDefaultReader =
        stream.get_reader().dyn_into().map_err(|e| text(&e))?;
    let decoder = web_sys::TextDecoder::new().map_err(|e| text(&e))?;
    let opts = web_sys::TextDecodeOptions::new();
    opts.set_stream(true);
    loop {
        let r = JsFuture::from(reader.read()).await.map_err(|e| text(&e))?;
        let done = Reflect::get(&r, &JsValue::from_str("done"))
            .map_err(|e| text(&e))?
            .as_bool()
            .unwrap_or(true);
        if done {
            push(Incoming::End { seq });
            return Ok(());
        }
        let value: Uint8Array = Reflect::get(&r, &JsValue::from_str("value"))
            .map_err(|e| text(&e))?
            .dyn_into()
            .map_err(|e| text(&e))?;
        let chunk = decoder
            .decode_with_js_u8_array_and_options(&value, &opts)
            .map_err(|e| text(&e))?;
        push(Incoming::Chunk { seq, text: chunk });
    }
}

/// An earlier build let a visitor paste an API key and keep it here. No
/// build asks for one now, so a key left in this browser is removed.
const OLD_KEY_SLOT: &str = "helmsman-playground/anthropic-api-key";

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// Removes any API key an earlier build stored in this browser.
pub fn clear_old_key() {
    if let Some(s) = local_storage() {
        let _ = s.remove_item(OLD_KEY_SLOT);
    }
}

/// The review screen's transport: one `fetch` per [`ReviewRequest`],
/// answered with its status, `Retry-After` and body whatever the status,
/// so the screen can show the box's refusal verbatim.
#[derive(Default)]
pub struct Http {
    inbox: Rc<RefCell<Vec<(Call, Answer)>>>,
}

impl Http {
    /// What arrived since the last call.
    pub fn drain(&mut self) -> Vec<(Call, Answer)> {
        std::mem::take(&mut *self.inbox.borrow_mut())
    }

    pub fn send(&mut self, req: ReviewRequest, ctx: &egui::Context) {
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let call = req.call.clone();
            let answer = send(req).await.unwrap_or_else(|why| Answer {
                status: 0,
                retry_after: None,
                body: why,
            });
            inbox.borrow_mut().push((call, answer));
            ctx.request_repaint();
        });
    }
}

/// What every call to the box sends: same-origin only, the browser's
/// session cookie with it (`HttpOnly`: this code never sees it), nothing
/// cached, and the page's origin. The box serves its pages with
/// `Referrer-Policy: no-referrer`, under which a browser sends `Origin:
/// null` even to the same origin; `same-origin` here makes it send the
/// real one, which the box checks beside the cookie. A mutating call
/// carries `X-Helmsman-Request: 1`, a header no cross-site form can send.
///
/// With a base origin ([`set_base`]) the call is cross-origin instead:
/// CORS, no cookie (the page has none there), and the token the person
/// gave for it ([`set_token`]) as `Authorization: Bearer`, which the node
/// answers a preflight for.
fn init(method: &str, url: &str) -> Result<(web_sys::RequestInit, web_sys::Headers), String> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_cache(web_sys::RequestCache::NoStore);
    let headers = web_sys::Headers::new().map_err(|e| text(&e))?;
    // Only a call that goes to the base origin is cross-origin: on a page
    // a box served with `?box=` pointing at a Skipper, the box's own
    // routes (sign-in, projects, the agent) stay same-origin with the
    // session cookie, and the Skipper's get its token.
    let remote = is_remote(url);
    if remote {
        init.set_mode(web_sys::RequestMode::Cors);
        init.set_credentials(web_sys::RequestCredentials::Omit);
        if let Some(token) = TOKEN.with(|t| t.borrow().clone()) {
            let (name, value) = crate::node_token::header(&token);
            headers.set(name, &value).map_err(|e| text(&e))?;
        }
    } else {
        init.set_mode(web_sys::RequestMode::SameOrigin);
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        init.set_referrer_policy(web_sys::ReferrerPolicy::SameOrigin);
    }
    if method != "GET" {
        headers.set("X-Helmsman-Request", "1").map_err(|e| text(&e))?;
    }
    Ok((init, headers))
}

/// Carries out `req` on the page's origin with the session cookie (see
/// [`init`]); nothing is cached or stored.
async fn send(req: ReviewRequest) -> Result<Answer, String> {
    let body = req.body.as_ref().map(|b| JsValue::from_str(b));
    let ctype = body.as_ref().map(|_| "application/json");
    let (method, url) = (req.method.as_str(), req.url.clone());
    drop(req);
    fetch(method, &url, body, ctype, None).await
}

/// One same-origin call (see [`init`]) with an optional body of type
/// `ctype`: its status, `Retry-After` and body whatever the status.
async fn fetch(
    method: &str,
    url: &str,
    body: Option<JsValue>,
    ctype: Option<&str>,
    give_up_after: Option<i32>,
) -> Result<Answer, String> {
    let window = web_sys::window().ok_or("no window")?;
    let (init, headers) = init(method, url)?;
    if let Some(s) = give_up_after {
        // A reply that never comes is no reply: a Stop is not left waiting.
        let controller = web_sys::AbortController::new().map_err(|e| text(&e))?;
        init.set_signal(Some(&controller.signal()));
        let abort = Closure::once_into_js(move || controller.abort());
        window
            .set_timeout_with_callback_and_timeout_and_arguments_0(abort.unchecked_ref(), s * 1000)
            .map_err(|e| text(&e))?;
    }
    if let Some(b) = &body {
        if let Some(t) = ctype {
            headers.set("Content-Type", t).map_err(|e| text(&e))?;
        }
        init.set_body(b);
    }
    init.set_headers(&headers);
    let request = web_sys::Request::new_with_str_and_init(url, &init).map_err(|e| text(&e))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    let retry_after = resp
        .headers()
        .get("Retry-After")
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse().ok());
    let body = JsFuture::from(resp.text().map_err(|e| text(&e))?)
        .await
        .map_err(|e| text(&e))?
        .as_string()
        .unwrap_or_default();
    Ok(Answer {
        status: resp.status(),
        retry_after,
        body,
    })
}

/// What the Agent tab's transport hands back.
pub enum ChatIn {
    Turn(crate::box_agent::Incoming),
    /// `GET /api/chat/status`: the status and the body.
    Status(u16, String),
}

/// The box Agent tab's transport: `POST /api/chat` read as a stream
/// (same-origin, the session cookie and `X-Helmsman-Request`, see
/// [`init`]), stopped with an `AbortController`; and the status read.
#[derive(Default)]
pub struct ChatHttp {
    inbox: Rc<RefCell<Vec<ChatIn>>>,
    abort: Option<web_sys::AbortController>,
}

impl ChatHttp {
    /// What arrived since the last call.
    pub fn drain(&mut self) -> Vec<ChatIn> {
        std::mem::take(&mut *self.inbox.borrow_mut())
    }

    /// Stops the turn streaming now, if any.
    pub fn abort(&mut self) {
        if let Some(c) = self.abort.take() {
            c.abort();
        }
    }

    pub fn status(&mut self, ctx: &egui::Context) {
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let a = fetch("GET", crate::box_agent::STATUS_URL, None, None, None)
                .await
                .unwrap_or_else(|why| Answer {
                    status: 0,
                    retry_after: None,
                    body: why,
                });
            inbox.borrow_mut().push(ChatIn::Status(a.status, a.body));
            ctx.request_repaint();
        });
    }

    pub fn send(&mut self, req: crate::box_agent::Request, ctx: &egui::Context) {
        self.abort();
        let controller = web_sys::AbortController::new().ok();
        let signal = controller.as_ref().map(web_sys::AbortController::signal);
        self.abort = controller;
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let seq = req.seq;
            let push = |i: crate::box_agent::Incoming| {
                inbox.borrow_mut().push(ChatIn::Turn(i));
                ctx.request_repaint();
            };
            if let Err(why) = chat(&req, signal.as_ref(), &push).await {
                push(crate::box_agent::Incoming::Failed { seq, why });
            }
        });
    }
}

/// `POST /api/chat`, its event stream handed over as it arrives.
async fn chat(
    req: &crate::box_agent::Request,
    signal: Option<&web_sys::AbortSignal>,
    push: &dyn Fn(crate::box_agent::Incoming),
) -> Result<(), String> {
    use web_sys::js_sys::{Reflect, Uint8Array};

    use crate::box_agent::Incoming;

    let seq = req.seq;
    let window = web_sys::window().ok_or("no window")?;
    let (init, headers) = init("POST", &req.url)?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|e| text(&e))?;
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&req.body));
    init.set_signal(signal);
    let request = web_sys::Request::new_with_str_and_init(&req.url, &init).map_err(|e| text(&e))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    if resp.status() != 200 {
        let b = JsFuture::from(resp.text().map_err(|e| text(&e))?)
            .await
            .map_err(|e| text(&e))?;
        let mut body = b.as_string().unwrap_or_default();
        crate::box_agent::cut(&mut body, 64 << 10);
        push(Incoming::Status {
            seq,
            status: resp.status(),
            body,
        });
        return Ok(());
    }
    let stream = resp.body().ok_or("no body")?;
    let reader: web_sys::ReadableStreamDefaultReader =
        stream.get_reader().dyn_into().map_err(|e| text(&e))?;
    let decoder = web_sys::TextDecoder::new().map_err(|e| text(&e))?;
    let opts = web_sys::TextDecodeOptions::new();
    opts.set_stream(true);
    loop {
        let r = JsFuture::from(reader.read()).await.map_err(|e| text(&e))?;
        let done = Reflect::get(&r, &JsValue::from_str("done"))
            .map_err(|e| text(&e))?
            .as_bool()
            .unwrap_or(true);
        if done {
            push(Incoming::End { seq });
            return Ok(());
        }
        let value: Uint8Array = Reflect::get(&r, &JsValue::from_str("value"))
            .map_err(|e| text(&e))?
            .dyn_into()
            .map_err(|e| text(&e))?;
        let chunk = decoder
            .decode_with_js_u8_array_and_options(&value, &opts)
            .map_err(|e| text(&e))?;
        push(Incoming::Chunk { seq, text: chunk });
    }
}

/// The project and force routes' transport: one `fetch` per [`PReq`],
/// its body bytes as they are (a `.zip`, a file, JSON).
#[derive(Default)]
pub struct ProjHttp {
    inbox: Rc<RefCell<Vec<(PCall, Answer)>>>,
}

impl ProjHttp {
    /// What arrived since the last call.
    pub fn drain(&mut self) -> Vec<(PCall, Answer)> {
        std::mem::take(&mut *self.inbox.borrow_mut())
    }

    pub fn send(&mut self, req: PReq, ctx: &egui::Context) {
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let body = req
                .body
                .as_ref()
                .map(|b| JsValue::from(web_sys::js_sys::Uint8Array::from(b.as_slice())));
            let ctype = body.as_ref().map(|_| req.ctype);
            // A call to the watched node goes to the `?box=` origin, as
            // the reads do: relative, it reached the page's own server (a
            // PUT of a module answered 501 there, 2026-11-24). The rest
            // are the serving box's own (projects, its agent).
            let url = if req.call.on_node() {
                absolute(&req.url)
            } else {
                req.url.clone()
            };
            // A press, and the Monitor's controls: a wait on a Skipper
            // that went off the network ends here and says so, not when
            // the browser gives up minutes later.
            let give_up = matches!(
                req.call,
                PCall::Control(..) | PCall::Register(_) | PCall::Registers
            )
            .then_some(GET_TIMEOUT_S);
            let answer = fetch(req.method, &url, body, ctype, give_up)
                .await
                .unwrap_or_else(|why| Answer {
                    status: 0,
                    retry_after: None,
                    body: why,
                });
            inbox.borrow_mut().push((req.call, answer));
            ctx.request_repaint();
        });
    }
}

/// The accounts service's transport (`crate::accounts`): CORS to its
/// origin with the session cookie (`credentials: include`; the cookie is
/// `HttpOnly`, this code never sees it), nothing cached. The status,
/// `etag`, `x-program-name` and body bytes come back whatever the status;
/// status 0 when there was no answer, the browser's words in the body.
#[derive(Default)]
pub struct AccountsHttp {
    inbox: Rc<RefCell<Vec<(crate::accounts::Call, crate::accounts::Reply)>>>,
    /// The sign-out sent at once if the page is shut or left.
    leave: Rc<RefCell<Option<crate::accounts::Req>>>,
    /// The `pagehide` listener is in place.
    hooked: bool,
}

impl AccountsHttp {
    /// `req` goes out, `keepalive`, the moment the page is hidden for
    /// good (`pagehide`: shut, reloaded or left) while it is armed.
    pub fn arm_leave(&mut self, req: Option<crate::accounts::Req>) {
        *self.leave.borrow_mut() = req;
        if self.hooked {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        let leave = Rc::clone(&self.leave);
        let on_hide = Closure::<dyn FnMut()>::new(move || {
            if let Some(req) = leave.borrow_mut().take() {
                send_keepalive(&req);
            }
        });
        self.hooked = window
            .add_event_listener_with_callback("pagehide", on_hide.as_ref().unchecked_ref())
            .is_ok();
        // It lives as long as the page.
        on_hide.forget();
    }

    /// What arrived since the last call.
    pub fn drain(&mut self) -> Vec<(crate::accounts::Call, crate::accounts::Reply)> {
        std::mem::take(&mut *self.inbox.borrow_mut())
    }

    pub fn send(&mut self, req: crate::accounts::Req, ctx: &egui::Context) {
        let (inbox, ctx) = (Rc::clone(&self.inbox), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let call = req.call.clone();
            let reply = accounts_fetch(req)
                .await
                .unwrap_or_else(|why| crate::accounts::Reply {
                    status: 0,
                    body: why.into_bytes(),
                    ..crate::accounts::Reply::default()
                });
            inbox.borrow_mut().push((call, reply));
            ctx.request_repaint();
        });
    }
}

/// Sends `req` with `keepalive`, so it outlives the page; its answer is
/// not read.
fn send_keepalive(req: &crate::accounts::Req) {
    let Some(window) = web_sys::window() else { return };
    let init = web_sys::RequestInit::new();
    init.set_method(req.method);
    init.set_mode(web_sys::RequestMode::Cors);
    init.set_credentials(web_sys::RequestCredentials::Include);
    // web-sys has no setter for `keepalive`; the field is plain JS.
    let _ = web_sys::js_sys::Reflect::set(&init, &JsValue::from_str("keepalive"), &JsValue::TRUE);
    let Ok(headers) = web_sys::Headers::new() else {
        return;
    };
    for (n, v) in &req.headers {
        if !matches!(*n, "origin" | "cookie") {
            let _ = headers.set(n, v);
        }
    }
    init.set_headers(&headers);
    if let Some(b) = &req.body {
        init.set_body(&JsValue::from(web_sys::js_sys::Uint8Array::from(b.as_slice())));
    }
    let _ = window.fetch_with_str_and_init(&req.url, &init);
}

async fn accounts_fetch(req: crate::accounts::Req) -> Result<crate::accounts::Reply, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = web_sys::RequestInit::new();
    init.set_method(req.method);
    init.set_mode(web_sys::RequestMode::Cors);
    init.set_credentials(web_sys::RequestCredentials::Include);
    init.set_cache(web_sys::RequestCache::NoStore);
    let headers = web_sys::Headers::new().map_err(|e| text(&e))?;
    for (n, v) in &req.headers {
        // The browser sends its own origin and cookie.
        if !matches!(*n, "origin" | "cookie") {
            headers.set(n, v).map_err(|_| format!("bad header {n}"))?;
        }
    }
    init.set_headers(&headers);
    if let Some(b) = &req.body {
        init.set_body(&JsValue::from(web_sys::js_sys::Uint8Array::from(b.as_slice())));
    }
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&req.url, &init))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    let head = |n: &str| resp.headers().get(n).ok().flatten();
    let buf = JsFuture::from(resp.array_buffer().map_err(|e| text(&e))?)
        .await
        .map_err(|e| text(&e))?;
    Ok(crate::accounts::Reply {
        status: resp.status(),
        etag: head("etag"),
        name: head("x-program-name").map(|n| crate::accounts::percent_decode(&n)),
        set_cookie: None,
        body: web_sys::js_sys::Uint8Array::new(&buf).to_vec(),
    })
}

/// One cross-origin `GET` of a public text file (the device library's
/// index on raw.githubusercontent.com): no credentials, CORS, the
/// browser's cache as it likes. Nothing from it is run; the caller parses
/// it with the same bounded parser the box uses.
#[derive(Default)]
pub struct TextFetch {
    inbox: Rc<RefCell<Option<Result<String, String>>>>,
}

impl TextFetch {
    /// The last fetch's result, once.
    pub fn take(&mut self) -> Option<Result<String, String>> {
        self.inbox.borrow_mut().take()
    }

    pub fn fetch(&mut self, url: &str, ctx: &egui::Context) {
        let (inbox, ctx, url) = (Rc::clone(&self.inbox), ctx.clone(), url.to_string());
        wasm_bindgen_futures::spawn_local(async move {
            let r = fetch_public(&url).await;
            *inbox.borrow_mut() = Some(r);
            ctx.request_repaint();
        });
    }
}

async fn fetch_public(url: &str) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::Cors);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    let request = web_sys::Request::new_with_str_and_init(url, &init).map_err(|e| text(&e))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|e| text(&e))?;
    if resp.status() != 200 {
        return Err(format!("HTTP {}", resp.status()));
    }
    JsFuture::from(resp.text().map_err(|e| text(&e))?)
        .await
        .map_err(|e| text(&e))?
        .as_string()
        .ok_or_else(|| "not text".to_string())
}

thread_local! {
    /// Files the user picked, read, and not taken yet.
    static PICKED: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    /// Why a picked file was not read, told in Messages.
    static PICK_ERRORS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The vendor's file picked for the agent (`device_vendor.rs`).
    static VENDOR_PICKED: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    /// Why that file was not read, said beside its button.
    static VENDOR_ERRORS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// A file picked for the design's documents (`documents.rs`).
    static DOCUMENTS_PICKED: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    /// Why that file was not read, said in the design window.
    static DOCUMENT_ERRORS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The pane layout file picked for View › Pane layouts… › Import.
    static LAYOUTS_PICKED: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    /// Why that file was not read, said in the popup.
    static LAYOUTS_ERRORS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

type Sink = &'static std::thread::LocalKey<RefCell<Vec<(String, Vec<u8>)>>>;
type Errors = &'static std::thread::LocalKey<RefCell<Vec<String>>>;

/// Opens the browser's file picker (`accept`: `.zip,.st,.xml,.l5x`); the
/// file chosen arrives through [`take_picked`].
pub fn pick_file(accept: &str, ctx: &egui::Context) {
    pick_into(accept, ctx, crate::app::pick_refusal, &PICKED, &PICK_ERRORS);
}

/// Opens the picker for the vendor's file the agent reads (EDS, IODD,
/// manual); the file arrives through [`take_vendor_picked`], its refusal
/// through [`take_vendor_errors`].
pub fn pick_vendor_file(ctx: &egui::Context) {
    pick_into(
        crate::device_vendor::ACCEPT,
        ctx,
        crate::device_vendor::pick_refusal,
        &VENDOR_PICKED,
        &VENDOR_ERRORS,
    );
}

/// Opens the picker for a document's `.md` or `.txt` file; a file too
/// large is refused before it is read ([`crate::documents::pick_refusal`]).
pub fn pick_document_file(ctx: &egui::Context) {
    pick_into(
        crate::documents::ACCEPT,
        ctx,
        crate::documents::pick_refusal,
        &DOCUMENTS_PICKED,
        &DOCUMENT_ERRORS,
    );
}

/// The documents' files picked since the last call: name and bytes.
#[must_use]
pub fn take_documents_picked() -> Vec<(String, Vec<u8>)> {
    DOCUMENTS_PICKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Why the documents' files picked since the last call were not read.
#[must_use]
pub fn take_document_errors() -> Vec<String> {
    DOCUMENT_ERRORS.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Opens the picker for a pane layout file (`crate::pane_layout`); the
/// file arrives through [`take_layouts_picked`], its refusal through
/// [`take_layouts_errors`].
pub fn pick_layouts_file(ctx: &egui::Context) {
    pick_into(
        crate::pane_layout::ACCEPT,
        ctx,
        crate::pane_layout::pick_refusal,
        &LAYOUTS_PICKED,
        &LAYOUTS_ERRORS,
    );
}

/// The pane layout files picked since the last call: name and bytes.
#[must_use]
pub fn take_layouts_picked() -> Vec<(String, Vec<u8>)> {
    LAYOUTS_PICKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Why the pane layout files picked since the last call were not read.
#[must_use]
pub fn take_layouts_errors() -> Vec<String> {
    LAYOUTS_ERRORS.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// The vendor's files picked since the last call: name and bytes.
#[must_use]
pub fn take_vendor_picked() -> Vec<(String, Vec<u8>)> {
    VENDOR_PICKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Why the vendor's files picked since the last call were not read.
#[must_use]
pub fn take_vendor_errors() -> Vec<String> {
    VENDOR_ERRORS.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

fn pick_into(
    accept: &str,
    ctx: &egui::Context,
    refusal: fn(&str, f64) -> Option<String>,
    picked: Sink,
    errors: Errors,
) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(input) = doc
        .create_element("input")
        .ok()
        .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    input.set_type("file");
    input.set_accept(accept);
    let ctx = ctx.clone();
    let picker = input.clone();
    let on_change = Closure::once_into_js(move || {
        let Some(file) = picker.files().and_then(|l| l.get(0)) else {
            return;
        };
        let name = file.name();
        // Before the whole file is read into the page.
        if let Some(why) = refusal(&name, file.size()) {
            errors.with(|p| p.borrow_mut().push(why));
            ctx.request_repaint();
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            match JsFuture::from(file.array_buffer()).await {
                Ok(buf) => {
                    let bytes = web_sys::js_sys::Uint8Array::new(&buf).to_vec();
                    picked.with(|p| p.borrow_mut().push((name, bytes)));
                }
                Err(e) => errors.with(|p| {
                    p.borrow_mut()
                        .push(format!("{name} could not be read: {}", text(&e)));
                }),
            }
            ctx.request_repaint();
        });
    });
    input.set_onchange(Some(on_change.unchecked_ref()));
    input.click();
}

/// The files picked since the last call: name and bytes.
#[must_use]
pub fn take_picked() -> Vec<(String, Vec<u8>)> {
    PICKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Why the files picked since the last call were not read.
#[must_use]
pub fn take_pick_errors() -> Vec<String> {
    PICK_ERRORS.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Clicks a hidden link to `href` that downloads as `name`.
fn click_download(href: &str, name: &str) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(a) = doc
        .create_element("a")
        .ok()
        .and_then(|e| e.dyn_into::<web_sys::HtmlAnchorElement>().ok())
    else {
        return;
    };
    a.set_href(href);
    a.set_download(name);
    a.click();
}

/// Downloads a same-origin `url` (the box's `GET .../zip`) as `name`.
pub fn download_url(url: &str, name: &str) {
    click_download(url, name);
}

/// Downloads `bytes` made in the page as `name`, of type `mime`.
pub fn download_bytes(name: &str, bytes: &[u8], mime: &str) {
    let array = web_sys::js_sys::Array::new();
    array.push(&web_sys::js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &opts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    click_download(&url, name);
    // Not at once: Safari starts the download after the click returns and
    // fails on a URL already revoked.
    let revoke = Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 10_000);
    }
}

/// The simulation's projects in `localStorage`. Every access is wrapped:
/// a private window, blocked site data or a full quota throws, and the
/// page then keeps its projects in memory (`sim_projects`).
#[derive(Debug, Default)]
pub struct LocalProjects;

const PROJECTS_SLOT: &str = "helmsman-canvas/projects";
/// What the projects slot held when this page could not read it.
const PROJECTS_BACKUP_SLOT: &str = "helmsman-canvas/projects.backup";

fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window()
        .ok_or("no window")?
        .local_storage()
        .map_err(|e| text(&e))?
        .ok_or_else(|| "no localStorage".into())
}

/// One `localStorage` slot (the Trend's pins: `box_trend.rs`), every
/// access wrapped as for [`LocalProjects`].
#[derive(Debug)]
pub struct LocalSlot(pub &'static str);

impl crate::sim_projects::Storage for LocalSlot {
    fn load(&self) -> Result<Option<String>, String> {
        storage()?.get_item(self.0).map_err(|e| text(&e))
    }

    fn save(&mut self, value: &str) -> Result<(), String> {
        storage()?.set_item(self.0, value).map_err(|e| text(&e))
    }

    fn keyed(&self, suffix: &str) -> Option<Box<dyn crate::sim_projects::Storage>> {
        Some(Box::new(LocalKey(format!("{}/{suffix}", self.0))))
    }
}

/// A `localStorage` slot named at run time (one person's desk).
#[derive(Debug)]
pub struct LocalKey(String);

impl crate::sim_projects::Storage for LocalKey {
    fn load(&self) -> Result<Option<String>, String> {
        storage()?.get_item(&self.0).map_err(|e| text(&e))
    }

    fn save(&mut self, value: &str) -> Result<(), String> {
        storage()?.set_item(&self.0, value).map_err(|e| text(&e))
    }
}

/// The diagram's personal layouts in `localStorage` (`arrange.rs`), every
/// access wrapped as for [`LocalProjects`].
#[derive(Debug, Default)]
pub struct LocalArrangements;

const ARRANGEMENTS_SLOT: &str = "helmsman-canvas/arrangements";

impl crate::sim_projects::Storage for LocalArrangements {
    fn load(&self) -> Result<Option<String>, String> {
        storage()?.get_item(ARRANGEMENTS_SLOT).map_err(|e| text(&e))
    }

    fn save(&mut self, value: &str) -> Result<(), String> {
        storage()?
            .set_item(ARRANGEMENTS_SLOT, value)
            .map_err(|e| text(&e))
    }
}

impl crate::sim_projects::Storage for LocalProjects {
    fn load(&self) -> Result<Option<String>, String> {
        storage()?.get_item(PROJECTS_SLOT).map_err(|e| text(&e))
    }

    fn save(&mut self, value: &str) -> Result<(), String> {
        storage()?.set_item(PROJECTS_SLOT, value).map_err(|e| text(&e))
    }

    fn backup(&mut self, value: &str) -> Result<(), String> {
        storage()?
            .set_item(PROJECTS_BACKUP_SLOT, value)
            .map_err(|e| text(&e))
    }
}

/// Puts what the page copied on the clipboard where the browser will not
/// let egui do it: a page served over plain HTTP from a LAN address is not
/// a secure context, so `navigator.clipboard` is missing and every Copy
/// button, Ctrl+C and selection copy did nothing (Nick, 2026-11-24: "The
/// copy buttons don't do shit"). There the frame's copy commands are taken
/// here and copied the older way, through a hidden text area and
/// `execCommand("copy")`, while the click that asked is still the page's
/// user gesture. In a secure context egui's own copy is left alone.
pub fn take_copies(ctx: &egui::Context) {
    let Some(window) = web_sys::window() else { return };
    if window.is_secure_context() {
        return;
    }
    let texts: Vec<String> = ctx.output_mut(|o| {
        let mut taken = Vec::new();
        o.commands.retain(|c| match c {
            egui::OutputCommand::CopyText(t) => {
                taken.push(t.clone());
                false
            }
            _ => true,
        });
        taken
    });
    for t in texts {
        if let Err(why) = copy_by_command(&window, &t) {
            web_sys::console::warn_1(&JsValue::from_str(&format!("copy failed: {why}")));
        }
    }
}

fn copy_by_command(window: &web_sys::Window, copied_text: &str) -> Result<(), String> {
    let document = window.document().ok_or("no document")?;
    let body = document.body().ok_or("no body")?;
    let area: web_sys::HtmlTextAreaElement = document
        .create_element("textarea")
        .map_err(|e| text(&e))?
        .dyn_into()
        .map_err(|_| "not a textarea".to_string())?;
    area.set_value(copied_text);
    // Off screen, and never scrolls the page or shows a keyboard.
    let _ = area.set_attribute("readonly", "");
    let _ = area.set_attribute("style", "position:fixed;top:-1000px;left:-1000px;opacity:0");
    body.append_child(&area).map_err(|e| text(&e))?;
    area.select();
    let html: web_sys::HtmlDocument = document
        .dyn_into()
        .map_err(|_| "not an HTML document".to_string())?;
    let copied = html.exec_command("copy").map_err(|e| text(&e));
    let _ = body.remove_child(&area);
    match copied {
        Ok(true) => Ok(()),
        Ok(false) => Err("the browser refused the copy".into()),
        Err(why) => Err(why),
    }
}

thread_local! {
    /// A user name and password the sign-in form handed over, not taken yet.
    /// Held only until the next frame passes them to the login call.
    static LOGIN_SUBMITTED: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    /// The sign-in form was closed (Esc or Cancel).
    static LOGIN_CLOSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const LOGIN_ID: &str = "helmsman-login";

fn css(c: egui::Color32) -> String {
    let [r, g, b, _] = c.to_array();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Shows the box sign-in as a real HTML form, so the browser's own
/// password manager can save and fill it; the canvas draws no password
/// field of its own for it. Call every frame the sign-in is open: the
/// form is made once, then its colours, the box's words (`problem`) and
/// the button follow. A submit arrives through [`take_login`], Esc or
/// Cancel through [`take_login_closed`]. The password is never stored by
/// the page: it passes from the field to the login call and no further.
pub fn show_login_form(ctx: &egui::Context, t: &crate::theme::Theme, problem: Option<&str>, busy: bool) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(root) = doc
        .get_element_by_id(LOGIN_ID)
        .or_else(|| make_login_form(&doc, ctx))
    else {
        return;
    };
    let _ = root.set_attribute(
        "style",
        &format!(
            "--bg:{};--fg:{};--muted:{};--rule:{};--accent:{};--bad:{}",
            css(t.panel),
            css(t.fg),
            css(t.muted),
            css(t.rule),
            css(t.accent),
            css(t.ink(egui::Color32::from_rgb(255, 110, 100))),
        ),
    );
    if let Ok(Some(p)) = root.query_selector(".problem") {
        p.set_text_content(Some(problem.unwrap_or("")));
    }
    if let Ok(Some(b)) = root.query_selector("button[type=submit]")
        && let Ok(b) = b.dyn_into::<web_sys::HtmlButtonElement>()
    {
        b.set_disabled(busy);
    }
}

fn make_login_form(doc: &web_sys::Document, ctx: &egui::Context) -> Option<web_sys::Element> {
    let root = doc.create_element("div").ok()?;
    root.set_id(LOGIN_ID);
    root.set_inner_html(
        "<style>\
#helmsman-login{position:fixed;top:56px;right:12px;z-index:10;width:min(320px,calc(100vw - 24px));\
box-sizing:border-box;padding:14px;background:var(--bg);color:var(--fg);border:1px solid var(--rule);\
border-radius:8px;box-shadow:0 6px 24px rgba(0,0,0,.4);font:18px/1.3 Inter,system-ui,sans-serif}\
#helmsman-login h2{margin:0 0 10px;font-size:18px;font-weight:700}\
#helmsman-login input{display:block;width:100%;box-sizing:border-box;margin:0 0 8px;padding:6px 8px;\
font:inherit;color:var(--fg);background:transparent;border:1px solid var(--rule);border-radius:4px}\
#helmsman-login input:focus{outline:2px solid var(--accent);outline-offset:0}\
#helmsman-login button{font:inherit;padding:5px 12px;margin-right:8px;color:var(--fg);background:transparent;\
border:1px solid var(--rule);border-radius:4px;cursor:pointer}\
#helmsman-login button[type=submit]{border-color:var(--accent);font-weight:700}\
#helmsman-login button:disabled{opacity:.5;cursor:default}\
#helmsman-login .problem{margin:8px 0 0;color:var(--bad)}\
</style>\
<form method=\"post\" action=\"#\" autocomplete=\"on\">\
<h2>Sign in</h2>\
<input type=\"text\" name=\"username\" autocomplete=\"username\" placeholder=\"user\" \
title=\"Your user name on this box.\" aria-label=\"user\" autocapitalize=\"none\" spellcheck=\"false\">\
<input type=\"password\" name=\"password\" autocomplete=\"current-password\" placeholder=\"password\" \
title=\"Your password. Enter signs in. Your browser can remember it.\" aria-label=\"password\">\
<button type=\"submit\" title=\"Signs in to this box. A sign-in with a name and password lasts 12 hours; a PIN's lasts an hour, or 15 minutes unused.\">Sign in</button>\
<button type=\"button\" class=\"cancel\" title=\"Closes this without signing in (Esc).\">Cancel</button>\
<p class=\"problem\" role=\"alert\"></p>\
</form>",
    );
    let form = root.query_selector("form").ok()??;
    let on_submit = {
        let root = root.clone();
        let ctx = ctx.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            e.prevent_default();
            let value = |sel: &str| {
                root.query_selector(sel)
                    .ok()
                    .flatten()
                    .and_then(|i| i.dyn_into::<web_sys::HtmlInputElement>().ok())
                    .map(|i| i.value())
                    .unwrap_or_default()
            };
            let pair = (value("input[name=username]"), value("input[name=password]"));
            LOGIN_SUBMITTED.with(|s| *s.borrow_mut() = Some(pair));
            ctx.request_repaint();
        })
    };
    form.add_event_listener_with_callback("submit", on_submit.as_ref().unchecked_ref())
        .ok()?;
    on_submit.forget();
    let close = {
        let ctx = ctx.clone();
        Closure::<dyn FnMut()>::new(move || {
            LOGIN_CLOSED.with(|c| c.set(true));
            ctx.request_repaint();
        })
    };
    if let Ok(Some(cancel)) = root.query_selector(".cancel") {
        let _ = cancel.add_event_listener_with_callback("click", close.as_ref().unchecked_ref());
    }
    // Keys typed in the form are the form's: the canvas must not see them
    // (a letter would be a shortcut). Esc closes.
    let keys = {
        let ctx = ctx.clone();
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |e: web_sys::KeyboardEvent| {
            e.stop_propagation();
            if e.key() == "Escape" {
                LOGIN_CLOSED.with(|c| c.set(true));
                ctx.request_repaint();
            }
        })
    };
    let _ = root.add_event_listener_with_callback("keydown", keys.as_ref().unchecked_ref());
    let _ = root.add_event_listener_with_callback("keyup", keys.as_ref().unchecked_ref());
    keys.forget();
    close.forget();
    doc.body()?.append_child(&root).ok()?;
    if let Ok(Some(user)) = root.query_selector("input[name=username]")
        && let Ok(user) = user.dyn_into::<web_sys::HtmlElement>()
    {
        let _ = user.focus();
    }
    Some(root)
}

/// Removes the sign-in form (after a sign-in, or when it is closed): the
/// browser then offers to save the password it saw submitted.
pub fn hide_login_form() {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    if let Some(root) = doc.get_element_by_id(LOGIN_ID) {
        root.remove();
        // The keyboard back to the page's canvas: left on the bare page
        // after Esc, Cancel or a sign-in, no key reached the app until a
        // click on it (the tester's find, 2026-11-27).
        if let Some(canvas) = doc
            .get_element_by_id("canvas")
            .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = canvas.focus();
        }
    }
}

/// The user name and password the form was submitted with, if it was.
#[must_use]
pub fn take_login() -> Option<(String, String)> {
    LOGIN_SUBMITTED.with(|s| s.borrow_mut().take())
}

/// Whether the form was closed with Esc or Cancel since the last call.
#[must_use]
pub fn take_login_closed() -> bool {
    LOGIN_CLOSED.with(std::cell::Cell::take)
}
