//! Open control: screens on the plant network read the values an operator
//! may change, change them inside their limits and Stop the machine, with
//! no sign-in (card `hmi-box-open-controls`; Nick, 2026-12-13: "open, per
//! box, off by default"). A Skipper does the same over its own API
//! (docs/EDGE.md, "A write over the Skipper's own API").
//!
//! ```text
//! GET  /api/hmi                         the values a screen may see and change, and the programs' states
//! PUT  /api/hmi/values/{module}/{param} {value}: one param, inside its limits
//! POST /api/hmi/stop                    stop every program
//! POST /api/hmi/modules/{name}/stop     stop one program
//! GET  /api/settings/open-hmi           a session: whether it is on, who set it and when
//! PUT  /api/settings/open-hmi           engineer session: {open: true | false}
//! ```
//!
//! **Off by default, per box.** The setting is kept in the state folder
//! ([`FILE`]); a box that never turned it on, or whose file is missing or
//! unreadable, is closed. While it is off every `/api/hmi` route answers
//! 403 with the reason (the route exists and the engineer has it off; an
//! older box without it answers 401 as for any route), and nothing else
//! is read. Turning it on or off takes the session that may stop a
//! program ([`super::control`]: an engineer, at least the policy's
//! output-affecting role), and every change of it is audited.
//!
//! **What it reaches, and nothing else.** The values are the running
//! programs' params ([`crate::manifest::Param`]), the box's own mark for a
//! value someone at the machine sets: the approval policy already lets the
//! operator role change a param inside its range ([`crate::policy`], the
//! `param` tier). A write is that change, made by the same path an
//! approved param proposal takes ([`super::approve::apply_open`]):
//! classified from the two change sets, checked against the range,
//! swapped in between two scans and committed as a snapshot, so the
//! history and a rollback cover it. A box whose policy keeps params to the
//! engineer (or wants a replay for them) lists them as not open and
//! refuses the write. Stop is [`super::control`]'s Stop. Never Run,
//! Restart, a deploy, a signal, a force or any other route: those keep
//! their sign-in.
//!
//! **Who did it.** Every write and every Stop that acted is audited with
//! the address the request came from (`source: "hmi"`). An address can be
//! set by anyone on the network, so it says where to look, not who. A
//! refusal that names no value (a malformed body, a name the box does not
//! have) is only logged, as on the Skipper.
//!
//! **A flood.** The audit log refuses rather than forgets, so open
//! requests draw on a budget of [`PER_MINUTE`] audited requests a minute
//! between them: past it a write is refused (429) and logged only. A Stop
//! is never refused for it; one that found nothing running is audited
//! while the budget lasts and logged after.
//!
//! **Web pages.** A tokenless write a browser sends from a page must come
//! from the box's own page: the `X-Helmsman-Request` header and an
//! `Origin` (or `Referer`) of this box ([`super::login::same_origin`]),
//! and a `Host` that is the address the connection reached (an IP
//! address, or `localhost` on the box itself), so a page on another site
//! that renames itself to the box's address (DNS rebinding) is refused
//! too. A panel or a script that is no browser sends neither header and
//! is not asked. The Skipper serves no page of its own, so it keeps a
//! list of the pages that may (card `skipper-open-writes-from-pages`);
//! the box's list is its own page alone.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use helmsman_io::{Ty, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::swap::{Control, SwapError};
use super::{Ctx, Request, Response, audit, audit_full, clean, is_json, render, wall};
use crate::Status;
use crate::manifest::Manifest;
use crate::policy::{Role, Tier};
use crate::store::{ChangeSet, ModuleFiles};

/// The setting's file in the box's state folder.
pub const FILE: &str = "open-hmi.json";

/// What the file starts with.
const FORMAT: &str = "helmsman-open-hmi 1";

/// Audited open requests a minute, between every screen.
pub const PER_MINUTE: u32 = 20;

/// Longest body a write reads, in bytes: `{"value": ...}` is short.
const MAX_BODY: usize = 256;

/// The setting as kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Kept {
    open: bool,
    /// Who set it last (`alice (engineer)`), and when (Unix seconds).
    by: Option<String>,
    at: u64,
}

/// The audit budget: what is left, and when it was last topped up.
#[derive(Debug)]
struct Budget {
    left: f64,
    at: Instant,
}

/// The open-control setting and its budget.
#[derive(Debug)]
pub struct Open {
    file: Option<PathBuf>,
    kept: Mutex<Kept>,
    budget: Mutex<Budget>,
}

impl Default for Open {
    fn default() -> Self {
        Self::new(None, Kept::default())
    }
}

impl Open {
    fn new(file: Option<PathBuf>, kept: Kept) -> Self {
        Self {
            file,
            kept: Mutex::new(kept),
            budget: Mutex::new(Budget {
                left: f64::from(PER_MINUTE),
                at: Instant::now(),
            }),
        }
    }

    /// The setting kept in `file` (`<state-dir>/open-hmi.json`): off when
    /// the file is missing, and off (with the reason, for the journal) when
    /// it cannot be read or is not one this build wrote.
    #[must_use]
    pub fn in_file(file: PathBuf) -> (Self, Option<String>) {
        let read = crate::project::read_file(&file, 4096);
        let (kept, warning) = match read {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Kept::default(), None),
            Err(e) => (
                Kept::default(),
                Some(format!("{}: {e}; open control is off", file.display())),
            ),
            Ok(bytes) => match parse(&bytes) {
                Some(k) => (k, None),
                None => (
                    Kept::default(),
                    Some(format!(
                        "{}: not a setting this build reads; open control is off",
                        file.display()
                    )),
                ),
            },
        };
        (Self::new(Some(file), kept), warning)
    }

    fn kept(&self) -> Kept {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether screens with no sign-in are let in.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).open
    }

    /// Sets it, the file first: when the file refuses, nothing changes.
    fn set(&self, k: Kept) -> Result<(), String> {
        if let Some(file) = &self.file {
            let text = json!({ "format": FORMAT, "open": k.open, "by": k.by, "at": k.at }).to_string();
            let written = (|| {
                let dir = file.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
                let name = file
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| std::io::Error::other("no file name"))?;
                std::fs::create_dir_all(dir)?;
                crate::project::write_atomic(dir, name, text.as_bytes())
            })();
            written.map_err(|e| e.to_string())?;
        }
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = k;
        Ok(())
    }

    /// Takes one audited request from the budget, if one is left.
    fn spend(&self) -> bool {
        let mut b = self.budget.lock().unwrap_or_else(PoisonError::into_inner);
        let per_s = f64::from(PER_MINUTE) / 60.0;
        let now = Instant::now();
        b.left = (b.left + now.duration_since(b.at).as_secs_f64() * per_s).min(f64::from(PER_MINUTE));
        b.at = now;
        if b.left >= 1.0 {
            b.left -= 1.0;
            true
        } else {
            false
        }
    }
}

fn parse(bytes: &[u8]) -> Option<Kept> {
    let j: Json = serde_json::from_slice(bytes).ok()?;
    if j["format"].as_str() != Some(FORMAT) {
        return None;
    }
    Some(Kept {
        open: j["open"].as_bool()?,
        by: j["by"].as_str().map(str::to_string),
        at: j["at"].as_u64().unwrap_or(0),
    })
}

/// What a refusal says, with `changed: false`.
fn refusal(status: u16, why: &str) -> Response {
    Response::json(status, &json!({ "error": why, "changed": false }))
}

/// Logs a refusal that is not audited (it names no value, or the budget
/// is spent), with the address.
fn logged(ctx: &Ctx, req: &Request, peer: IpAddr, status: u16, why: &str) -> Response {
    (ctx.cfg.log)(&format!(
        "api: open HMI from {peer}: {} {} -> {status}: {}",
        clean(&req.method),
        clean(&req.path),
        clean(why)
    ));
    refusal(status, why)
}

/// Audits `detail` and answers `body`, or 507 when the log is full (and
/// then nothing may have been done: callers audit before acting).
fn audited(ctx: &Ctx, req: &Request, status: u16, body: &Json, detail: &str) -> Response {
    match audit(ctx, req, status, detail) {
        Some(_) => Response::json(status, body),
        None => audit_full(),
    }
}

const OFF: &str = "open control is off on this box: screens with no sign-in may not read its values, change them or stop it. An engineer turns it on in the box's settings (Open control), or sign in.";

/// Every request under `/api/hmi`, whatever credential it carries (none
/// is needed or read).
pub(super) fn handle(req: &mut Request, ctx: &Ctx) -> Response {
    req.source = "hmi";
    // A request made in process (MCP) has no address and never gets here
    // by its allow list; refused all the same.
    let Some(peer) = req.peer.map(|p| p.ip()) else {
        return refusal(403, "open control answers screens on the network only");
    };
    let segs: Vec<String> = req.segments.clone();
    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
    if !ctx.hmi.is_open() {
        let why = if req.method == "GET" {
            OFF.to_string()
        } else {
            format!("{OFF} Nothing was changed.")
        };
        (ctx.cfg.log)(&format!(
            "api: open HMI from {peer}: {} {} -> 403: off",
            clean(&req.method),
            clean(&req.path)
        ));
        return Response::json(403, &json!({ "error": why, "open": false, "changed": false }));
    }
    let allow = match segs.as_slice() {
        ["api", "hmi"] => "GET",
        ["api", "hmi", "values", _, _] => "PUT",
        ["api", "hmi", "stop"] | ["api", "hmi", "modules", _, "stop"] => "POST",
        _ => return logged(ctx, req, peer, 404, "no such resource. Nothing was changed."),
    };
    if req.method != allow {
        return logged(ctx, req, peer, 405, "method not allowed. Nothing was changed.")
            .with("Allow", allow.into());
    }
    if let Err(why) = from_this_page(req) {
        // A read says so too: nothing was read.
        let why = why.replace("Nothing was changed.", "Nothing was read or changed.");
        return logged(ctx, req, peer, 403, &why);
    }
    match segs.as_slice() {
        ["api", "hmi"] => Response::json(200, &catalogue(ctx)),
        ["api", "hmi", "values", module, param] => write(req, ctx, peer, module, param),
        ["api", "hmi", "stop"] => stop(req, ctx, peer, None),
        ["api", "hmi", "modules", name, "stop"] => stop(req, ctx, peer, Some(name)),
        _ => logged(ctx, req, peer, 404, "no such resource. Nothing was changed."),
    }
}

/// Whether a screen with no sign-in may change params here, and why not.
fn writable(ctx: &Ctx) -> Result<(), String> {
    let Some(a) = &ctx.approval else {
        return Err(
            "this box takes no changes (it has no approval policy), so its values are shown and not changed"
                .into(),
        );
    };
    if ctx.box_.snapshots.is_none() {
        return Err("this box keeps no snapshots (--store), and every change is kept as one, so its values are shown and not changed".into());
    }
    let rule = a.policy.rule(Tier::Param);
    if rule.role > Role::Operator || rule.replay {
        return Err(format!(
            "this box's approval policy keeps a param change to the {} role{}, so an engineer changes these values signed in",
            rule.role,
            if rule.replay { " with a sim replay" } else { "" }
        ));
    }
    Ok(())
}

/// `GET /api/hmi`: every param of the running programs with its value,
/// type, limits and unit, whether a screen may change it, and each
/// program's state.
fn catalogue(ctx: &Ctx) -> Json {
    let c = ctx.catalog();
    let view = ctx.box_.live.view();
    let can = writable(ctx);
    let write = if can.is_ok() { json!("open") } else { Json::Null };
    let mut values = Vec::new();
    for m in &c.modules {
        for p in m.manifest.iter().flat_map(|man| &man.params) {
            values.push(json!({
                "module": m.name,
                "name": p.name,
                "type": render::ty(p.ty()),
                "value": render::value(Some(p.value)),
                "min": render::value(p.range.map(|r| r.0)),
                "max": render::value(p.range.map(|r| r.1)),
                "unit": p.unit,
                "write": write,
            }));
        }
    }
    let modules: Vec<Json> = super::control::modules(ctx, &c, &view)
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| json!({ "name": m["name"], "status": m["status"] }))
        .collect();
    json!({
        "open": true,
        "write": if can.is_ok() { "open" } else { "engineer" },
        "why": can.err(),
        "stop": ctx.approval.is_some(),
        "values": values,
        "modules": modules,
        "per_minute": PER_MINUTE,
    })
}

/// The `Host` a page named, without its port.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or_default();
    }
    match host.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    }
}

/// Whether `req` may be answered: its `Host` must be the box's own address
/// (a rebinding page reaches the box under a name of its own, with or
/// without an `Origin`), and a request a browser sends from a page must
/// come from the box's own page.
fn from_this_page(req: &Request) -> Result<(), &'static str> {
    let page = req.header("origin").next().is_some() || req.header("referer").next().is_some();
    if page {
        super::login::same_origin(req).map_err(|_| {
            "refused: the request came from a web page that is not this box's own; open control is taken only from the box's page or from a screen that is no browser. Nothing was changed."
        })?;
    }
    let host = req.header("host").next().unwrap_or_default();
    let name = host_name(host);
    let me = req.local.map(|l| l.ip().to_canonical());
    let at_me = match name.parse::<IpAddr>() {
        Ok(ip) => me.is_some_and(|me| me == ip.to_canonical()),
        Err(_) => name.eq_ignore_ascii_case("localhost") && me.is_some_and(|me| me.is_loopback()),
    };
    if at_me {
        Ok(())
    } else {
        Err(
            "refused: open control answers only a request made to the box's own IP address, not to a name. Use the box's address. Nothing was changed.",
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    value: Json,
}

/// `PUT /api/hmi/values/{module}/{param}`.
#[allow(clippy::too_many_lines)]
fn write(req: &Request, ctx: &Ctx, peer: IpAddr, module: &str, param: &str) -> Response {
    if !is_json(req) {
        return logged(
            ctx,
            req,
            peer,
            415,
            "send the value as JSON (Content-Type: application/json): {\"value\": ...}. Nothing was changed.",
        );
    }
    if req.body.len() > MAX_BODY {
        return logged(
            ctx,
            req,
            peer,
            413,
            "the body is longer than a value. Nothing was changed.",
        );
    }
    let Ok(body) = serde_json::from_slice::<Body>(&req.body) else {
        return logged(
            ctx,
            req,
            peer,
            400,
            "expected JSON {\"value\": true | 12 | 3.5}. Nothing was changed.",
        );
    };
    let c = ctx.catalog();
    let found = c.module(module).and_then(|k| {
        let m = &c.modules[k];
        let p = m
            .manifest
            .as_ref()?
            .params
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(param))?;
        Some((m.name.clone(), p.clone()))
    });
    let Some((module, p)) = found else {
        return logged(
            ctx,
            req,
            peer,
            404,
            &format!(
                "this box has no value {}.{} a screen may change; read GET /api/hmi for the list. Nothing was changed.",
                clean(module),
                clean(param)
            ),
        );
    };
    let name = format!("{module}.{}", p.name);
    let to = match (p.ty(), &body.value) {
        (Ty::Bool, Json::Bool(b)) => Some(Value::Bool(*b)),
        (Ty::Int, Json::Number(n)) => whole(n).map(Value::Int),
        (Ty::Real, Json::Number(n)) => n.as_f64().filter(|x| x.is_finite()).map(Value::Real),
        _ => None,
    };
    let Some(to) = to else {
        return logged(
            ctx,
            req,
            peer,
            400,
            &format!(
                "{name} takes {}; that value is not one. Nothing was changed.",
                match p.ty() {
                    Ty::Bool => "true or false",
                    Ty::Int => "a whole number",
                    Ty::Real => "a number",
                }
            ),
        );
    };
    let label = format!("open HMI from {peer}: {name}");
    if !ctx.hmi.spend() {
        return logged(
            ctx,
            req,
            peer,
            429,
            &format!(
                "too many changes from screens with no sign-in (at most {PER_MINUTE} a minute between them); wait a minute and send it again. Nothing was changed."
            ),
        )
        .with("Retry-After", "60".into());
    }
    if let Err(why) = writable(ctx) {
        let why = format!("{why}. Nothing was changed.");
        return audited(
            ctx,
            req,
            403,
            &json!({ "error": why, "changed": false }),
            &format!("{label} refused: {why}"),
        );
    }
    if !p.admits(to) {
        let (lo, hi) = p.range.map_or((Json::Null, Json::Null), |(a, b)| {
            (render::value(Some(a)), render::value(Some(b)))
        });
        let unit = p.unit.as_deref().map_or_else(String::new, |u| format!(" {u}"));
        let why = format!(
            "{name} takes {lo} to {hi}{unit}; {} is outside. Nothing was changed.",
            render::value(Some(to))
        );
        return audited(
            ctx,
            req,
            422,
            &json!({ "error": why, "min": lo, "max": hi, "changed": false }),
            &format!("{label} refused: {} outside {lo}..{hi}", render::value(Some(to))),
        );
    }
    if p.value == to {
        return audited(
            ctx,
            req,
            200,
            &json!({ "name": name, "written": false, "value": render::value(Some(to)), "why": "it already holds that value" }),
            &format!("{label}: already {}, nothing to change", render::value(Some(to))),
        );
    }
    let label = format!(
        "{label}: {} -> {}",
        render::value(Some(p.value)),
        render::value(Some(to))
    );
    let pname = p.name.clone();
    super::approve::apply_open(
        req,
        ctx,
        &label,
        &format!("open HMI ({peer})"),
        json!({ "name": name, "value": render::value(Some(to)) }),
        |running| with_param(running, &module, &pname, to),
    )
}

/// A whole number sent as `12`, `12.0` or `1.2e1` (as the Skipper takes
/// it); `None` for a fraction or one past what a float holds exactly.
fn whole(n: &serde_json::Number) -> Option<i64> {
    n.as_i64().or_else(|| {
        n.as_f64()
            .filter(|x| x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_992.0)
            // In range and whole: exact.
            .map(|x| {
                #[allow(clippy::cast_possible_truncation)]
                let i = x as i64;
                i
            })
    })
}

/// `running` with one param of one module set to `to`, the rest as it is.
fn with_param(running: &ChangeSet, module: &str, param: &str, to: Value) -> Result<ChangeSet, (u16, String)> {
    let gone = || {
        (
            409,
            "the program changed meanwhile and no longer has this value; read the values again. Nothing was changed."
                .to_string(),
        )
    };
    let files = running.modules.get(module).ok_or_else(gone)?;
    let mut m = Manifest::parse(&files.manifest).map_err(|_| gone())?;
    let p = m.params.iter_mut().find(|q| q.name == param).ok_or_else(gone)?;
    if !p.admits(to) {
        return Err((
            409,
            "the program changed meanwhile and this value's limits with it; read the values again. Nothing was changed."
                .into(),
        ));
    }
    p.value = to;
    let mut cs = running.clone();
    cs.modules.insert(
        module.to_string(),
        ModuleFiles {
            manifest: m.render(),
            code: files.code.clone(),
        },
    );
    cs.validate().map_err(|errs| {
        (
            422,
            format!(
                "the box would not keep this change ({}). Nothing was changed.",
                errs.join("; ")
            ),
        )
    })?;
    Ok(cs)
}

/// `POST /api/hmi/stop` (`which` `None`: every program) and `POST
/// /api/hmi/modules/{name}/stop`. Never refused for the budget.
fn stop(req: &Request, ctx: &Ctx, peer: IpAddr, which: Option<&str>) -> Response {
    let Some(approval) = &ctx.approval else {
        return logged(
            ctx,
            req,
            peer,
            404,
            "this box takes no changes, so its programs cannot be stopped from here. Nothing was changed.",
        );
    };
    let c = ctx.catalog();
    let view = ctx.box_.live.view();
    let names: Vec<(usize, String)> = match which {
        Some(name) => match c.module(name) {
            Some(k) => vec![(k, c.modules[k].name.clone())],
            None => {
                return logged(
                    ctx,
                    req,
                    peer,
                    404,
                    &format!("this box runs no program {}. Nothing was changed.", clean(name)),
                );
            }
        },
        None => c
            .modules
            .iter()
            .enumerate()
            .map(|(k, m)| (k, m.name.clone()))
            .collect(),
    };
    let by = format!("open HMI ({peer})");
    let (mut stopped, mut already, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for (k, name) in names {
        // Always sent: the view is a tick late and indexed by the catalog
        // a deploy may just have swapped, so a Run or a deploy a moment ago
        // can still read Stopped. A Stop of a stopped program changes
        // nothing. It counts as "already" (no new Stop for the budget)
        // only when the box noted it stopped and the view agrees.
        let noted = ctx
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&name)
            && view.modules.get(k).is_some_and(|m| m.status == Status::Stopped);
        match super::control::act(ctx, &approval.swap, &name, Control::Stop, &by) {
            Ok(_) if noted => already.push(name),
            Ok(_) => stopped.push(name),
            Err(SwapError::Refused(errs)) => failed.push(json!({ "module": name, "why": errs.join("; ") })),
            Err(e) => failed.push(json!({ "module": name, "why": e.to_string() })),
        }
    }
    let detail = format!(
        "open HMI from {peer}: stop{}: stopped [{}], already stopped [{}]{}",
        which.map_or_else(String::new, |n| format!(" {}", clean(n))),
        stopped.join(", "),
        already.join(", "),
        if failed.is_empty() {
            String::new()
        } else {
            format!(", NOT STOPPED {}", Json::Array(failed.clone()))
        }
    );
    let (status, body) = if failed.is_empty() {
        (
            200,
            json!({ "stopped": stopped, "already": already, "by": by, "at": wall() }),
        )
    } else {
        (
            503,
            json!({
                "error": "the box did not take the Stop for every program in time; the ones listed under failed may still run. Send Stop again, and if it keeps failing stop the machine at its own stop button.",
                "stopped": stopped,
                "already": already,
                "failed": failed,
            }),
        )
    };
    // A Stop that acted is audited whatever the budget says (it is
    // bounded: only a Run, which needs a sign-in, makes another possible).
    let acted = !stopped.is_empty() || status != 200;
    if acted || ctx.hmi.spend() {
        // Done already: a full log cannot undo a Stop, so it is answered.
        let _ = audit(ctx, req, status, &detail);
    } else {
        (ctx.cfg.log)(&format!("api: {detail} (not audited: over the budget)"));
    }
    Response::json(status, &body)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    open: bool,
}

/// `GET /api/settings/open-hmi`: whether open control is on, who set it
/// last and when.
pub(super) fn get_setting(ctx: &Ctx) -> Response {
    let k = ctx.hmi.kept();
    Response::json(
        200,
        &json!({
            "open": k.open,
            "by": k.by,
            "at": (k.at > 0).then_some(k.at),
            "write": writable(ctx).err().map_or("open", |_| "engineer"),
            "kept": ctx.hmi.file.is_some(),
        }),
    )
}

/// `PUT /api/settings/open-hmi` `{open}`: an engineer's session (the one
/// that may stop a program). Audited, refusals too.
pub(super) fn put_setting(req: &Request, ctx: &Ctx) -> Response {
    let refuse = |status: u16, why: &str, detail: &str| {
        audited(
            ctx,
            req,
            status,
            &json!({ "error": why, "changed": false }),
            detail,
        )
    };
    let Some(approval) = &ctx.approval else {
        return refuse(
            404,
            "this box takes no changes, so open control cannot be turned on here. Nothing was changed.",
            "open HMI setting: not on this box",
        );
    };
    let least = approval
        .policy
        .rule(Tier::OutputAffecting)
        .role
        .max(Role::Engineer);
    let who = match &req.session {
        Some(p) if p.role >= least => p.label(),
        Some(p) => {
            return refuse(
                403,
                &format!(
                    "turning open control on or off needs an {least} login; this session is {}. Nothing was changed.",
                    p.label()
                ),
                &format!("open HMI setting refused: role below {least}"),
            );
        }
        None => {
            return refuse(
                403,
                &format!(
                    "turning open control on or off needs an {least} login session (POST /api/login); the box token does not. Nothing was changed."
                ),
                "open HMI setting refused: no session",
            );
        }
    };
    if !is_json(req) {
        return refuse(
            415,
            "Content-Type must be application/json. Nothing was changed.",
            "open HMI setting: not JSON",
        );
    }
    let Ok(Setting { open }) = serde_json::from_slice::<Setting>(&req.body) else {
        return refuse(
            400,
            "expected JSON {\"open\": true | false}. Nothing was changed.",
            "open HMI setting: malformed",
        );
    };
    let was = ctx.hmi.is_open();
    let word = if open { "on" } else { "off" };
    let at = wall();
    // Audited before it acts, so a full log turns nothing on.
    let detail = if was == open {
        format!("open HMI setting: already {word}, set again by {who}")
    } else {
        format!("open HMI turned {word} by {who}")
    };
    if audit(ctx, req, 202, &format!("{detail}; keeping")).is_none() {
        return audit_full();
    }
    if let Err(e) = ctx.hmi.set(Kept {
        open,
        by: Some(who.clone()),
        at,
    }) {
        let why = format!(
            "the box could not keep the setting ({e}); open control is {} as it was. Nothing was changed.",
            if was { "on" } else { "off" }
        );
        let _ = audit(ctx, req, 500, &format!("open HMI setting failed: {why}"));
        return Response::json(500, &json!({ "error": why, "changed": false }));
    }
    let _ = audit(ctx, req, 200, &detail);
    Response::json(
        200,
        &json!({ "open": open, "by": who, "at": at, "changed": was != open }),
    )
}
