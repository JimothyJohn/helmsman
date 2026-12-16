//! Applying a proposal and rolling back: the only two ways the box API
//! changes what runs, both through the same checks, in this order:
//!
//! 1. The target change set is known (a stored proposal's, or a snapshot's)
//!    and, for a proposal, it was drafted against what runs now (else 409:
//!    stale, draft it again).
//! 2. The WASM driver files the target map names are read once
//!    ([`crate::driver_dir`]: the project being deployed or the running
//!    one, then the box's folder), the step from what runs to the target
//!    is classified with them ([`crate::policy::classify_with`]: a driver
//!    whose bytes differ from what the links run is output-affecting) and
//!    the policy's rule for that tier looked up.
//! 3. The role named in the body is at least the rule's (else 403, and no
//!    PIN is checked, so no attempt is spent).
//! 4. If the rule wants one, the body names a sim replay
//!    (`POST .../replay`) whose base and content hashes are exactly what
//!    runs and the target, covering at least the policy's window (else 428).
//! 5. The role's PIN (else 403, or 429 while entry is locked).
//! 6. Every module of the target compiles (else 422). If the target
//!    brings another I/O map, calendar or driver bytes, they load (else
//!    422, a bad driver file named) and the modules bind to them (else
//!    409).
//! 7. The scan thread swaps the whole module set between ticks
//!    ([`super::swap`]), and with another map or calendar reloads the
//!    table, the calendar and the device links around it
//!    ([`super::swap::SwapHandle::reload`]); a link that will not start or
//!    a refusal there changes nothing (409).
//! 8. The snapshot store commits the target with author, prompt, approver
//!    and time; if that fails the scan thread is swapped back (500).
//!
//! Applies are serialized: two racing applies of conflicting proposals see
//! one win and the other refused as stale, never half of each. Every
//! outcome is in the audit log with the role, the tier and both snapshot
//! ids; an apply that acts writes an entry before (so a full log stops it)
//! and one after, which (like the answer's `state`) says what the swap did
//! to the running values: kept, reset, dropped ([`super::carry`]).

use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::carry;
use super::store::Stored;
use super::swap::{Plant, Reloaded, SwapHandle, compile_set};
use super::{Ctx, Note, Request, Response, audit_full, record, wall};
use crate::driver_dir::Found;
use crate::drivers::Drivers;
use crate::layout::Layout;
use crate::policy::account::{Logins, Mode, Principal};
use crate::policy::pin::{Gate, Refused};
use crate::policy::{Class, Policy, Role, Tier, classify_with};
use crate::replay;
use crate::store::{ChangeSet, Meta, SnapshotId};

/// Everything the approval path needs.
#[derive(Debug)]
pub struct Approval {
    pub policy: Policy,
    pub gate: Gate,
    pub plant: Plant,
    pub swap: SwapHandle,
}

/// A sim replay of one step, kept so an apply can cite it.
#[derive(Debug, Clone)]
pub struct Evidence {
    pub id: u64,
    /// What ran when it was made.
    pub base: SnapshotId,
    /// What it replayed.
    pub content: SnapshotId,
    /// The recorded window it covered.
    pub window: Duration,
    /// Some real input ran on a stand-in (a replay on a Skipper's map):
    /// this replay is never evidence for a change on this box, whatever
    /// content it names. Kept here, not read back from `json`.
    pub stand_ins: bool,
    pub json: Json,
}

/// Replays, bounded; refuses when full.
#[derive(Debug)]
pub struct Replays {
    cap: usize,
    inner: Mutex<Vec<Evidence>>,
}

impl Replays {
    #[must_use]
    pub const fn new(cap: usize) -> Self {
        Self {
            cap,
            inner: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, mut e: Evidence) -> Option<Evidence> {
        let mut v = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if v.len() >= self.cap {
            return None;
        }
        e.id = v.len() as u64 + 1;
        e.json["replay"] = json!(e.id);
        v.push(e.clone());
        Some(e)
    }

    #[must_use]
    pub fn get(&self, id: u64) -> Option<Evidence> {
        let v = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        usize::try_from(id)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| v.get(i).cloned())
    }
}

/// What an apply or rollback names.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    Proposal(&'a str),
    Snapshot(&'a str),
    /// A project, built from its folder as it is now (a deploy).
    Project(&'a str),
}

/// What the approver sends: `{replay?}` with a login session, `{role, pin,
/// replay?}` with the box token on a box without accounts. The PIN never
/// leaves this struct except into the [`Gate`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    role: Option<String>,
    pin: Option<String>,
    replay: Option<u64>,
}

/// Whose approval this is.
enum Approver {
    /// A login session: the account's role, nothing the body says.
    Session(Principal),
    /// A role PIN (only on a box without accounts), checked at step 5.
    Pin(Role, String),
}

impl Approver {
    const fn role(&self) -> Role {
        match self {
            Self::Session(p) => p.role,
            Self::Pin(r, _) => *r,
        }
    }

    /// The person approving, when an account's session is.
    fn person(&self) -> Option<&str> {
        match self {
            Self::Session(p) => p.person(),
            Self::Pin(..) => None,
        }
    }

    /// For details and the store's history: `alice (engineer)`, `operator
    /// (PIN)` for a role-PIN session, or the PIN's role.
    fn who(&self) -> String {
        match self {
            Self::Session(p) => p.label(),
            Self::Pin(r, _) => r.to_string(),
        }
    }
}

/// Who the request approves as, or the refusal: a session must not name
/// a role or PIN (its account's role, or the role its PIN opened, is the
/// one it has), and a PIN is refused once the box has accounts.
fn approver(req: &Request, appr: &Approval, body: Body) -> Result<Approver, (u16, String)> {
    if let Some(p) = &req.session {
        if body.role.is_some() || body.pin.is_some() {
            let what = match p.person() {
                Some(user) => format!("its account ({user}, {})", p.role),
                None => format!("the role its PIN opened ({})", p.role),
            };
            return Err((
                400,
                format!("a login session approves as {what}; send only {{\"replay\": N}}, no role or PIN"),
            ));
        }
        return Ok(Approver::Session(p.clone()));
    }
    match appr.gate.logins().map(Logins::mode) {
        Some(Mode::Accounts(_)) => {
            return Err((
                403,
                "this box has accounts: role PINs are off; log in (POST /api/login) and approve with that session"
                    .into(),
            ));
        }
        Some(Mode::Broken(_)) => {
            return Err((
                503,
                "the box's accounts file cannot be used, so nothing can be approved (see its journal)".into(),
            ));
        }
        None | Some(Mode::Pins) => {}
    }
    let (Some(role), Some(pin)) = (body.role, body.pin) else {
        return Err((
            400,
            "expected JSON {\"role\": ..., \"pin\": ..., \"replay\": N}".into(),
        ));
    };
    let role =
        Role::parse(&role).ok_or((400, "role must be operator, engineer or integrator".to_string()))?;
    Ok(Approver::Pin(role, pin))
}

/// A refusal: audited, then answered (507 if the audit log is full).
fn refuse(ctx: &Ctx, req: &Request, status: u16, body: &Json, detail: &str, note: Note) -> Response {
    match record(ctx, req, status, detail, note) {
        Some(_) => Response::json(status, body),
        None => audit_full(),
    }
}

fn err(why: &str) -> Json {
    json!({ "error": why, "changed": false })
}

/// What [`prelude`] found.
struct Start<'c> {
    appr: &'c Approval,
    target: ChangeSet,
    proposal: Option<Stored>,
    /// A project's red requirement tests, one line each: a warning.
    red: Vec<String>,
    /// A project's lint overrides, as an audit line's tail.
    overrides: String,
    /// The non-blocking problems the answer lists: a project's, as the
    /// check lists them, or a stored proposal's own. `None` when the target
    /// has no list (a rollback, a proposal stored without one): the answer
    /// then leaves the key out rather than claim none.
    warnings: Option<Vec<Json>>,
}

/// The refusal of a deploy of project build `b` that a blocking lint
/// finding holds (`helmsman_iec::lint`, card `st-lints`): 422 with the
/// findings and how to override one, audited, nothing changed. `None` when
/// nothing holds it.
fn held_by_lint(ctx: &Ctx, req: &Request, label: &str, b: &crate::project::build::Built) -> Option<Response> {
    let held = super::projects::held(b);
    if held.is_empty() {
        return None;
    }
    let lines: Vec<String> = held.iter().map(ToString::to_string).collect();
    let ids: Vec<&str> = held.iter().filter_map(|d| d.id.as_deref()).collect();
    Some(refuse(
        ctx,
        req,
        422,
        &json!({
            "error": "the project holds a lint finding that blocks a deploy; fix it, or override it on its line with a pragma and a reason: {lint: off ID \"reason\"}",
            "changed": false,
            "held": lines,
            "warnings": super::projects::diags_json(&b.problems, "warning"),
        }),
        &format!(
            "{label}: held by lint {}: {}",
            ids.join(", "),
            super::clean(&lines.join("; "))
        ),
        Note::default(),
    ))
}

/// A bundle proposal whose modules hold a blocking lint finding: the 422
/// refusal and its audit line, or `None` when nothing blocks it.
fn bundle_held_by_lint(ctx: &Ctx, req: &Request, label: &str, cs: &ChangeSet) -> Option<Response> {
    let (held, _) = super::bundle::lint_findings(cs);
    if held.is_empty() {
        return None;
    }
    let ids: Vec<&str> = held
        .iter()
        .filter_map(|h| h.split_whitespace().nth(1))
        .map(|i| i.trim_end_matches(':'))
        .collect();
    Some(refuse(
        ctx,
        req,
        422,
        &super::bundle::lint_refusal(&held),
        &format!(
            "{label}: held by lint {}: {}",
            ids.join(", "),
            super::clean(&held.join("; "))
        ),
        Note::default(),
    ))
}

/// What every apply, rollback and replay starts with: the target exists
/// (404), the box has an approval path (501), and the target has a change
/// set (409). The approval path, the target change set, the proposal it
/// came from, and a project's red requirement tests (a warning: they
/// refuse nothing).
fn prelude<'c>(
    req: &Request,
    ctx: &'c Ctx,
    target_ref: Target<'_>,
    label: &str,
    io_map: Option<&str>,
) -> Result<Start<'c>, Response> {
    let mut red = Vec::new();
    let mut overrides = String::new();
    let mut warnings = None;
    let (cs, proposal) = match target_ref {
        Target::Proposal(id) => {
            let Some(p) = super::proposal_id(id).and_then(|id| ctx.box_.proposals.get(id)) else {
                let why = "no such proposal";
                return Err(refuse(
                    ctx,
                    req,
                    404,
                    &err(why),
                    &format!("{label}: {why}"),
                    Note::default(),
                ));
            };
            // A bundle's modules are held by the same blocking lints as a
            // project's deploy, whenever it was drafted.
            if p.json["kind"] == "bundle"
                && let Some(cs) = &p.change
                && let Some(r) = bundle_held_by_lint(ctx, req, label, cs)
            {
                return Err(r);
            }
            warnings = p.json["warnings"].as_array().cloned();
            (p.change.clone(), Some(p))
        }
        Target::Snapshot(id) => match super::snapshot(ctx, id) {
            Ok(cs) => (Some(cs), None),
            Err(r) => {
                let why = "no such snapshot";
                return Err(refuse(
                    ctx,
                    req,
                    r.status,
                    &err(why),
                    &format!("{label}: {why}"),
                    Note::default(),
                ));
            }
        },
        // The project's requirement tests run before it builds
        // (`helmsman_iec::spec`); a red one is carried to the answer and
        // the audit trail, and refuses nothing.
        Target::Project(name) => {
            match super::projects::red_tests(ctx, name)
                .and_then(|r| super::projects::built_with(ctx, name, io_map).map(|b| (b, r)))
            {
                Ok((b, r)) => {
                    // A blocking lint finding refuses, unlike a red test.
                    if let Some(r) = held_by_lint(ctx, req, label, &b) {
                        return Err(r);
                    }
                    overrides = super::projects::override_note(&b);
                    warnings = Some(super::projects::diags_json(&b.problems, "warning"));
                    red = r;
                    (Some(b.change), None)
                }
                Err((status, body, why)) => {
                    return Err(refuse(
                        ctx,
                        req,
                        status,
                        &body,
                        &format!("{label}: {why}"),
                        Note::default(),
                    ));
                }
            }
        }
    };
    let note = cs
        .as_ref()
        .map_or_else(Note::default, |cs| Note::target(cs.id(), None));
    let Some(appr) = &ctx.approval else {
        return Err(refuse(
            ctx,
            req,
            501,
            &err("this box has no approval path (approval-policy) configured; nothing was changed"),
            &format!("{label} refused: no approval path on this box"),
            note,
        ));
    };
    let Some(cs) = cs else {
        let why = "this proposal carries no change set: the box does not run module directories or a store";
        return Err(refuse(
            ctx,
            req,
            409,
            &err(why),
            &format!("{label}: no change set"),
            note,
        ));
    };
    Ok(Start {
        appr,
        target: cs,
        proposal,
        red,
        overrides,
        warnings,
    })
}

fn what(target_ref: Target<'_>) -> String {
    match target_ref {
        Target::Proposal(id) => format!("proposal {}", super::clean(id)),
        Target::Snapshot(id) => format!("rollback to {}", super::clean(id)),
        Target::Project(name) => format!("deploy of project {}", super::clean(name)),
    }
}

/// The `io_map` a replay request carries, if it does.
///
/// A project's replay takes an empty body, a JSON object with `io_map`
/// (text held to what a stored `io.map` may be; 422 if it is not) and/or
/// `replay` (null or a number, as an approval's body has it), and nothing
/// else: anything else is 400, so a misspelt key is never taken for "no
/// map". A proposal's or rollback's replay takes no map (400), and its
/// other bodies are read as they always were.
fn replay_io_map(req: &Request, project: bool) -> Result<Option<String>, (u16, String)> {
    if !project {
        return match serde_json::from_slice::<Json>(&req.body) {
            Ok(Json::Object(o)) if o.contains_key("io_map") => {
                Err((400, "only a project's replay takes an I/O map".to_string()))
            }
            _ => Ok(None),
        };
    }
    if req.body.is_empty() {
        return Ok(None);
    }
    let o = match serde_json::from_slice::<Json>(&req.body) {
        Ok(Json::Object(o)) => o,
        Ok(_) => return Err((400, "expected a JSON object: {\"io_map\": text}".to_string())),
        Err(_) => return Err((400, "expected JSON: {\"io_map\": text}".to_string())),
    };
    if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "io_map" | "replay")) {
        return Err((400, format!("unknown field {}", super::clean(k))));
    }
    if !matches!(o.get("replay"), None | Some(Json::Null | Json::Number(_))) {
        return Err((400, "replay is a number".to_string()));
    }
    match o.get("io_map") {
        None => Ok(None),
        Some(Json::String(t)) => helmsman_project::check_text(t.as_bytes())
            .map(|t| Some(t.to_string()))
            .map_err(|e| (422, format!("io_map: {e}"))),
        Some(_) => Err((400, "io_map is text".to_string())),
    }
}

/// `POST /api/proposals/{id}/replay`, `POST /api/snapshots/{id}/replay`:
/// replays what runs and the target over the recorded window and keeps
/// the comparison as evidence an apply can cite.
#[allow(clippy::too_many_lines)]
pub(super) fn replay(req: &Request, ctx: &Ctx, target_ref: Target<'_>) -> Response {
    let mut label = format!("replay of {}", what(target_ref));
    // A project's replay may carry the map to replay with, instead of the
    // one the project stores: used for this replay only, never stored.
    let io_map = match replay_io_map(req, matches!(target_ref, Target::Project(_))) {
        Ok(m) => m,
        Err((status, why)) => {
            return refuse(
                ctx,
                req,
                status,
                &err(&why),
                &format!("{label}: {why}"),
                Note::default(),
            );
        }
    };
    // The audit line says a map was given and which (its hash), never its text.
    let map_sha256 = io_map.as_deref().map(|m| crate::driver_dir::sha256(m.as_bytes()));
    if let Some(h) = &map_sha256 {
        label = format!("{label} on a given map (sha256 {h})");
    }
    let (appr, target) = match prelude(req, ctx, target_ref, &label, io_map.as_deref()) {
        Ok(s) => (s.appr, s.target),
        Err(r) => return r,
    };
    let content = target.id();
    let Some(running) = ctx.running() else {
        return refuse(
            ctx,
            req,
            409,
            &err("the box does not run a change set"),
            &format!("{label}: no running change set"),
            Note::target(content, None),
        );
    };
    let base = running.id();
    let note = Note::target(content, Some(base));
    let shape = ctx.shape();
    let Some(tap) = &shape.record else {
        return refuse(
            ctx,
            req,
            409,
            &err("nothing is recorded on this box"),
            &format!("{label}: no recording"),
            note,
        );
    };
    let found = ctx
        .sources(deploying(target_ref))
        .find_text(target.io_map.as_deref());
    let running_drivers = ctx.running_drivers();
    let layout = match reload_layout(&running, &target, &running_drivers, &found) {
        Ok(l) => l,
        Err(problems) => {
            return refuse(
                ctx,
                req,
                422,
                &json!({ "error": "the I/O map or calendar does not load", "problems": problems, "changed": false }),
                &format!("{label}: the I/O map or calendar does not load"),
                note,
            );
        }
    };
    let defaults = &appr.plant.defaults;
    let (cur, new) = match (compile_set(&running, defaults), compile_set(&target, defaults)) {
        (Ok(c), Ok(n)) => (c, n),
        (Err(e), _) | (_, Err(e)) => {
            return refuse(
                ctx,
                req,
                422,
                &json!({ "error": "a module does not compile", "problems": e, "changed": false }),
                &format!("{label}: does not compile"),
                note,
            );
        }
    };
    let plant = &appr.plant;
    // A given map is a Skipper's: its inputs the box has no recording of
    // run on stand-ins, so the program really runs (docs/ARCHITECTURE.md).
    let standing = io_map.is_some();
    let (rec, forced) = if standing {
        tap.snapshot_with_forces()
    } else {
        (tap.snapshot(), Vec::new())
    };
    let mut fed = None;
    let replayed = if standing {
        let target_table = layout.as_ref().map_or(&shape.table, |l| &l.table);
        replay::propose_standing_in(
            &shape.table,
            cur,
            target_table,
            new,
            (plant.i_len, plant.q_len),
            &rec,
            &forced,
        )
        .map(|(p, cov, f)| {
            fed = Some(f);
            (p.current, p.proposed, Some(cov))
        })
    } else if let Some(l) = &layout {
        // What runs, against what runs, and the target against its own
        // map and calendar: a signal the recording lacks is missing there.
        replay::propose_change(&shape.table, cur, &l.table, new, (plant.i_len, plant.q_len), &rec)
            .map(|(p, cov)| (p.current, p.proposed, Some(cov)))
    } else {
        let run = |m| replay::replay(&shape.table, plant.i_len, plant.q_len, m, &rec);
        run(cur).and_then(|c| run(new).map(|n| (c, n, None)))
    };
    let (current, proposed, coverage) = match replayed {
        Ok(x) => x,
        Err(e) => {
            return refuse(
                ctx,
                req,
                422,
                &err(&format!("the replay cannot run: {e}")),
                &format!("{label}: cannot run"),
                note,
            );
        }
    };
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    let summary =
        |s: &replay::Summary| json!({ "rises": s.rises, "changes": s.changes, "on_ms": ms(s.on_time) });
    let signals: Vec<Json> = replay::compare(&current, &proposed)
        .iter()
        .map(|d| {
            json!({
                "signal": d.signal,
                "current": summary(&d.current),
                "proposed": summary(&d.proposed),
                "identical": d.identical,
                "extra_rises": d.extra_rises(),
                "current_track": track_json(current.track(&d.signal)),
                "proposed_track": track_json(proposed.track(&d.signal)),
            })
        })
        .collect();
    let faults: Vec<Json> = proposed
        .faults
        .iter()
        .map(|(at, m, f)| json!({ "at_ms": ms(*at), "module": m, "fault": super::render::fault(*f) }))
        .collect();
    let window = rec.end.saturating_sub(rec.start);
    let stood_in = fed.as_ref().is_some_and(|f| !f.stand_ins.is_empty());
    let reload = coverage.map(|cov| {
        let unrecorded: Vec<Json> = cov
            .unrecorded
            .iter()
            .map(|(m, s)| json!({ "module": m, "signal": s }))
            .collect();
        let retyped: Vec<&str> = cov.changed.iter().map(|m| m.signal.as_str()).collect();
        let held: Vec<&str> = {
            let mut v: Vec<&str> = cov.unrecorded.iter().map(|(m, _)| m.as_str()).collect();
            v.dedup();
            v
        };
        let complete = cov.is_complete() && !stood_in;
        let note = if let Some(f) = fed.as_ref().filter(|_| stood_in) {
            format!(
                "the proposed modules ran against the proposed I/O map and calendar; the box has no recording of {}, so they ran on FALSE or 0 there",
                f.stand_ins.join(", ")
            )
        } else if cov.is_complete() {
            "the proposed modules ran against the proposed I/O map and calendar; the recording fed every signal they read".to_string()
        } else {
            format!(
                "the proposed modules ran against the proposed I/O map and calendar; signals the recording does not have were missing (or, for box-driven outputs, safe), so {} held wherever they read one",
                held.join(", ")
            )
        };
        json!({
            "io_map_changed": running.io_map != target.io_map,
            "calendar_changed": running.calendar != target.calendar,
            "drivers_changed": running_drivers != found.drivers,
            "unrecorded": unrecorded,
            "retyped": retyped,
            "complete": complete,
            "note": note,
        })
    });
    let mut json = json!({
        "base": base.to_string(),
        "content": content.to_string(),
        "start_ms": ms(rec.start),
        "end_ms": ms(rec.end),
        "window_ms": ms(window),
        "ticks": proposed.ticks,
        "signals": signals,
        "faults": faults,
        "reload": reload,
        "every_module_ran": proposed.every_module_ran(),
    });
    if matches!(target_ref, Target::Project(_)) {
        // The exact map text replayed: the one given, else the project's
        // stored io.map (null: it has none).
        json["io_map_sha256"] = json!(map_sha256.clone().or_else(|| {
            target
                .io_map
                .as_deref()
                .map(|m| crate::driver_dir::sha256(m.as_bytes()))
        }));
    }
    if let Some(f) = &fed {
        json["stand_ins"] = json!(f.stand_ins);
        json["recorded_inputs"] = json!(f.recorded);
    }
    let ev = Evidence {
        id: 0,
        base,
        content,
        window,
        stand_ins: stood_in,
        json,
    };
    let Some(ev) = ctx.replays.push(ev) else {
        return refuse(
            ctx,
            req,
            507,
            &err("too many replays"),
            &format!("{label}: full"),
            note,
        );
    };
    let detail = format!(
        "{label} (replay {}): {} ms window, {} signal(s) differ",
        ev.id,
        ms(window),
        signals.iter().filter(|s| s["identical"] == json!(false)).count()
    );
    match record(ctx, req, 201, &detail, note) {
        Some(_) => Response::json(201, &ev.json).with("Location", format!("/api/replays/{}", ev.id)),
        None => audit_full(),
    }
}

/// Most steps of one signal's track a replay's JSON carries; the
/// summaries are exact however long the track.
pub const MAX_TRACK: usize = 2000;

/// A replayed output as the chart draws it: its type and the value after
/// each tick at which it changed (`[at_ms, value]`, the first tick
/// included; `null` while its module was held or faulted), at most
/// [`MAX_TRACK`] of them (`truncated` past that). `null` when the replay
/// does not drive the signal.
fn track_json(t: Option<&replay::Track>) -> Json {
    let Some(t) = t else { return Json::Null };
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    let steps: Vec<Json> = t
        .changes
        .iter()
        .take(MAX_TRACK)
        .map(|(at, v)| json!([ms(*at), super::render::value(*v)]))
        .collect();
    json!({
        "module": t.module,
        "type": super::render::ty(t.ty),
        "steps": steps,
        "truncated": t.changes.len() > MAX_TRACK,
    })
}

/// Who approved, for the store's history.
fn meta(target: Target<'_>, p: Option<&Stored>, by: &Approver) -> Meta {
    if let Target::Project(name) = target {
        return Meta {
            author: format!("project {name}"),
            prompt: format!("deployed from project {name}"),
            approver: Some(by.who()),
            time_ms: i64::try_from(wall()).unwrap_or(i64::MAX).saturating_mul(1000),
        };
    }
    let (author, prompt) = p.map_or_else(
        || ("box API (rollback)".to_string(), String::new()),
        |p| {
            let author = p.json["manifest"]["author"]
                .as_str()
                .map_or_else(|| "box API (param change)".to_string(), str::to_string);
            let prompt = p.json["manifest"]["prompt"]
                .as_array()
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(Json::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|s| !s.is_empty())
                .or_else(|| p.json["note"].as_str().map(str::to_string))
                .unwrap_or_default();
            (author, prompt)
        },
    );
    Meta {
        author,
        prompt,
        approver: Some(match by {
            Approver::Session(_) => by.who(),
            Approver::Pin(role, _) => format!("{role} (PIN)"),
        }),
        time_ms: i64::try_from(wall()).unwrap_or(i64::MAX).saturating_mul(1000),
    }
}

/// `POST /api/proposals/{id}/apply` and `POST /api/snapshots/{id}/rollback`.
#[allow(clippy::too_many_lines)]
pub(super) fn apply(req: &Request, ctx: &Ctx, target_ref: Target<'_>) -> Response {
    let label = what(target_ref);
    let Start {
        appr,
        target,
        proposal,
        red,
        overrides,
        warnings,
    } = match prelude(req, ctx, target_ref, &label, None) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let content = target.id();
    let body: Body = match serde_json::from_slice(&req.body) {
        Ok(b) => b,
        // serde's message can quote the body, PIN included: never echoed.
        Err(_) => {
            return refuse(
                ctx,
                req,
                400,
                &err(
                    "expected JSON {\"replay\": N} with a login session, or {\"role\": ..., \"pin\": ..., \"replay\": N}",
                ),
                &format!("{label}: malformed approval"),
                Note::target(content, None),
            );
        }
    };
    let replay_id = body.replay;
    let by = match approver(req, appr, body) {
        Ok(a) => a,
        Err((status, why)) => {
            return refuse(
                ctx,
                req,
                status,
                &err(&why),
                &format!("{label} refused: {why}"),
                Note::target(content, None),
            );
        }
    };
    let role = by.role();
    let who = by.who();
    // What the install review said, for the approval's audit lines.
    let review_note = proposal
        .as_ref()
        .map_or_else(String::new, |p| super::review::audit_note(&p.json));
    if ctx.box_.snapshots.is_none() {
        return refuse(
            ctx,
            req,
            409,
            &err("applying commits a snapshot; this box has no store (--store)"),
            &format!("{label}: no snapshot store"),
            Note::target(content, None).by(role),
        );
    }
    // One apply at a time, from here to the commit.
    let _one = ctx.applying.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(running) = ctx.running() else {
        return refuse(
            ctx,
            req,
            409,
            &err("the box does not run a change set"),
            &format!("{label}: no running change set"),
            Note::target(content, None).by(role),
        );
    };
    let base = running.id();
    let note = Note::target(content, Some(base)).by(role);
    if let Some(p) = &proposal
        && p.json["base"].as_str() != Some(base.to_string().as_str())
    {
        return refuse(
            ctx,
            req,
            409,
            &err("stale: the box has changed since this proposal was drafted; draft it again"),
            &format!("{label}: stale (drafted against another snapshot)"),
            note,
        );
    }
    // The driver files the target map names, read once: what is
    // classified is what loads.
    let found = ctx
        .sources(deploying(target_ref))
        .find_text(target.io_map.as_deref());
    let running_drivers = ctx.running_drivers();
    let class = classify_with(&running, &target, &running_drivers, &found.drivers);
    let tier = class.tier;
    let needed = appr.policy.rule(tier);
    let reasons: Vec<Json> = class
        .reasons
        .iter()
        .map(|(t, why)| json!({ "tier": t.as_str(), "why": why }))
        .collect();
    let refused = |status: u16, why: &str| {
        refuse(
            ctx,
            req,
            status,
            &json!({ "error": why, "tier": tier.as_str(), "reasons": reasons, "changed": false }),
            &format!("{label} refused ({tier}, {who}): {why}"),
            note,
        )
    };
    if role < needed.role {
        return refused(
            403,
            &format!("a {tier} change needs the {} role or above", needed.role),
        );
    }
    if needed.replay {
        let Some(n) = replay_id else {
            return refused(
                428,
                &format!("a {tier} change needs a sim replay of exactly this change first (POST .../replay)"),
            );
        };
        let Some(ev) = ctx.replays.get(n) else {
            return refused(428, "no such replay");
        };
        if ev.content != content || ev.base != base {
            return refused(
                428,
                "that replay was of different content or another running box; replay this change",
            );
        }
        if ev.stand_ins {
            return refused(
                428,
                "that replay ran inputs the box has no recording of on simulated stand-in values, so it is not evidence for a change on this box; replay this change without a given I/O map",
            );
        }
        if ev.window < appr.policy.min_replay {
            return refused(
                428,
                &format!(
                    "that replay covers {} s; the policy wants at least {} s",
                    ev.window.as_secs(),
                    appr.policy.min_replay.as_secs()
                ),
            );
        }
    }
    // A session's password was checked at login, and the session itself
    // (live, account unchanged) before routing.
    let checked = match &by {
        Approver::Session(_) => Ok(()),
        Approver::Pin(role, pin) => appr.gate.check(*role, pin),
    };
    match checked {
        Ok(()) => {}
        Err(Refused::Wrong) => return refused(403, "wrong PIN"),
        Err(Refused::Locked(wait)) => {
            let secs = wait.as_secs().max(1);
            return match record(
                ctx,
                req,
                429,
                &format!("{label} refused ({tier}, {who}): PIN entry locked"),
                note,
            ) {
                Some(_) => Response::json(
                    429,
                    &json!({ "error": "too many wrong PINs; PIN entry is locked", "retry_after_s": secs, "changed": false }),
                )
                .with("Retry-After", secs.to_string()),
                None => audit_full(),
            };
        }
    }
    let defaults = &appr.plant.defaults;
    // The running set compiled when it landed (or at the last deploy),
    // and a compile is deterministic in the set and the defaults: its
    // module names are kept, so only the target is compiled again.
    let kept = ctx.running_names(running.id(), defaults);
    let (before, new) = match (
        kept.map_or_else(|| compile_set(&running, defaults).map(|o| carry::names(&o)), Ok),
        compile_set(&target, defaults),
    ) {
        (Ok(o), Ok(n)) => (o, n),
        (_, Err(e)) | (Err(e), _) => {
            return refuse(
                ctx,
                req,
                422,
                &json!({ "error": "a module does not compile", "problems": e, "changed": false }),
                &format!("{label} failed ({tier}, {who}): does not compile; nothing was changed"),
                note,
            );
        }
    };
    let layout = match reload_layout(&running, &target, &running_drivers, &found) {
        Ok(l) => l,
        Err(problems) => {
            return refuse(
                ctx,
                req,
                422,
                &json!({ "error": "the I/O map or calendar does not load", "problems": problems, "changed": false }),
                &format!(
                    "{label} failed ({tier}, {who}): the I/O map or calendar does not load; nothing was changed"
                ),
                note,
            );
        }
    };
    let loaded_drivers = layout.as_ref().map(|l| l.drivers.clone());
    // What the swap does to state is told against these (`carry`).
    let after: Vec<String> = new.iter().map(|m| m.name.clone()).collect();
    let landed_names = carry::names(&new);
    if let Some(l) = &layout {
        let fits = crate::Runtime::with_signals(appr.plant.i_len, appr.plant.q_len, new.clone(), &l.table);
        if let Err(errs) = fits {
            let problems: Vec<String> = errs.iter().map(ToString::to_string).collect();
            return refuse(
                ctx,
                req,
                409,
                &json!({ "error": "the modules do not fit the new I/O map or calendar", "problems": problems, "tier": tier.as_str(), "changed": false }),
                &format!(
                    "{label} failed ({tier}, {who}): the modules do not fit the new I/O map or calendar; nothing was changed"
                ),
                note,
            );
        }
    }
    if record(
        ctx,
        req,
        202,
        &format!(
            "{label}: approved ({tier}) by {who}{}{}; applying",
            red_note(&red),
            review_note
        ),
        note,
    )
    .is_none()
    {
        return audit_full();
    }
    let landed = match layout {
        None => appr
            .swap
            .run(new, target.clone())
            .map(|s| (s.catalog, s.carry, None)),
        Some(l) => appr.swap.reload(new, target.clone(), l).map(|r| {
            let Reloaded { swapped, links } = r;
            (
                swapped.catalog,
                swapped.carry,
                Some((swapped.table, swapped.record, links)),
            )
        }),
    };
    let (catalog, carried, reloaded) = match landed {
        Ok(x) => x,
        Err(e) => {
            let why = e.to_string();
            let _ = record(
                ctx,
                req,
                409,
                &format!("{label} failed ({tier}, {who}): {why}; nothing was changed"),
                note,
            );
            return Response::json(
                409,
                &json!({ "error": why, "tier": tier.as_str(), "changed": false }),
            );
        }
    };
    if let Some((_, _, links)) = &reloaded {
        ctx.links_changed(links);
    }
    let m = meta(target_ref, proposal.as_ref(), &by);
    let committed = {
        let store = ctx.box_.snapshots.as_ref().expect("checked above");
        let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
        match target_ref {
            Target::Proposal(_) | Target::Project(_) => store.commit(&target, &m),
            // The id asked for: a schema 3 snapshot with drivers is read
            // as `content` (without them), which the store commits.
            Target::Snapshot(id) => match SnapshotId::parse(id) {
                Some(to) => store.rollback(&to, &m),
                None => Err(crate::store::Error::NotFound(content)),
            },
        }
    };
    if let Err(e) = committed {
        // Only a refused commit needs the running modules again, so they
        // are compiled here and not on every deploy.
        let back = compile_set(&running, defaults)
            .map_err(|e| e.join("; "))
            .and_then(|old| swap_back(appr, ctx, old, &running, &running_drivers, reloaded.is_some()));
        let undone = match &back {
            Ok(()) => "the running box was swapped back".to_string(),
            Err(e) => format!("SWAPPING BACK FAILED ({e}): the box runs the new change set uncommitted"),
        };
        let why = format!("the snapshot store refused the commit ({e}); {undone}");
        let _ = record(
            ctx,
            req,
            500,
            &format!("{label} failed ({tier}, {who}): {why}"),
            note,
        );
        return Response::json(500, &json!({ "error": why, "changed": back.is_err() }));
    }
    let project = {
        // The running map, its drivers and the running project change as
        // one for whoever reads them together.
        let _view = ctx.view.write().unwrap_or_else(PoisonError::into_inner);
        let landed_id = target.id();
        ctx.set_running(target, catalog);
        ctx.keep_running_names(landed_id, *defaults, landed_names);
        if let Some(d) = loaded_drivers {
            ctx.set_running_drivers(d);
        }
        match target_ref {
            Target::Project(name) => {
                super::forces::release_all(ctx, "a project was deployed");
                Some(super::projects::deployed(ctx, name, content))
            }
            _ => None,
        }
    };
    ctx.bind_saved_passwords();
    let reload = reloaded.map(|(table, record, links)| {
        if let Some(table) = table {
            ctx.set_shape(Shape { table, record });
        }
        json!({
            "links_removed": links.removed,
            "links_added": links.added,
            "safed": links.safed,
            "notes": links.notes,
            "drivers": drivers_json(&found),
        })
    });
    let state = carry::describe(false, &before, &after, &carried);
    if let Some(mut p) = proposal {
        p.json["status"] = json!("applied");
        p.json["applied_state"] = state.clone();
        p.json["applied_by"] = json!(role.as_str());
        if let Some(user) = by.person() {
            p.json["approved_by"] = json!(user);
        }
        ctx.box_.proposals.update(p);
    }
    let undo = format!("/api/snapshots/{base}/rollback");
    let mut detail = format!(
        "{label}: applied ({tier}) by {who}, {base} -> {content}; state: {}",
        state["summary"].as_str().unwrap_or_default()
    );
    if let Some(r) = &reload {
        let _ = write!(detail, "; I/O map or calendar reloaded");
        for n in r["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            let _ = write!(detail, "; {n}");
        }
    }
    detail.push_str(&red_note(&red));
    detail.push_str(&overrides);
    detail.push_str(&review_note);
    let _ = record(ctx, req, 200, &detail, note);
    let mut answer = json!({
            "applied": true,
            "red": red,
            "tier": tier.as_str(),
            "reasons": reasons,
            "role": role.as_str(),
            "user": by.person(),
            "snapshot": content.to_string(),
            "previous": base.to_string(),
            "undo": undo,
            "reload": reload,
            "project": project,
            "state": state,
    });
    if let Some(w) = warnings {
        answer["warnings"] = Json::Array(w);
    }
    Response::json(200, &answer)
}

/// A param change from a screen with no sign-in (the open HMI,
/// [`super::hmi`]): `make` turns what runs into the target, with one
/// param value changed; it runs under the apply lock, so two screens
/// changing two values never undo each other. The same steps as [`apply`]
/// for that tier, with no approver: the step must classify as
/// [`Tier::Param`] and the policy must leave that tier to the operator
/// with no replay (the floor), else 403 and nothing is done. The swap, the
/// commit (author and approver `who`, the screen's address) and the swap
/// back on a refused commit are [`apply`]'s; every outcome is audited with
/// `label`. The 200 answer is `answer` with `written`, `snapshot` and
/// `previous`.
#[allow(clippy::too_many_lines)]
pub(super) fn apply_open(
    req: &Request,
    ctx: &Ctx,
    label: &str,
    who: &str,
    mut answer: Json,
    make: impl FnOnce(&ChangeSet) -> Result<ChangeSet, (u16, String)>,
) -> Response {
    let Some(appr) = &ctx.approval else {
        let why = "this box takes no changes (it has no approval policy), so its values cannot be changed here. Nothing was changed.";
        return refuse(
            ctx,
            req,
            409,
            &err(why),
            &format!("{label} refused: no approval path"),
            Note::default(),
        );
    };
    if ctx.box_.snapshots.is_none() {
        let why = "this box keeps no snapshots (--store), and every change is kept as one, so its values cannot be changed here. Nothing was changed.";
        return refuse(
            ctx,
            req,
            409,
            &err(why),
            &format!("{label}: no snapshot store"),
            Note::default(),
        );
    }
    let _one = ctx.applying.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(running) = ctx.running() else {
        let why =
            "the box does not run a change set, so its values cannot be changed here. Nothing was changed.";
        return refuse(
            ctx,
            req,
            409,
            &err(why),
            &format!("{label}: no running change set"),
            Note::default(),
        );
    };
    let base = running.id();
    let target = match make(&running) {
        Ok(t) => t,
        Err((status, why)) => {
            return refuse(
                ctx,
                req,
                status,
                &err(&why),
                &format!("{label} refused: {why}"),
                Note::default(),
            );
        }
    };
    let content = target.id();
    let note = Note::target(content, Some(base)).by(Role::Operator);
    let running_drivers = ctx.running_drivers();
    let class = classify_with(&running, &target, &running_drivers, &running_drivers);
    let rule = appr.policy.rule(Tier::Param);
    if class.tier != Tier::Param || rule.role > Role::Operator || rule.replay {
        let why = if class.tier == Tier::Param {
            format!(
                "this box's approval policy keeps a param change to the {} role{}, so a screen with no sign-in cannot make it; an engineer changes it signed in. Nothing was changed.",
                rule.role,
                if rule.replay { " with a sim replay" } else { "" }
            )
        } else {
            format!(
                "this is a {} change, not a param value inside its range, so a screen with no sign-in cannot make it. Nothing was changed.",
                class.tier
            )
        };
        return refuse(
            ctx,
            req,
            403,
            &err(&why),
            &format!("{label} refused ({}): {why}", class.tier),
            note,
        );
    }
    let defaults = &appr.plant.defaults;
    let (old, new) = match (compile_set(&running, defaults), compile_set(&target, defaults)) {
        (Ok(o), Ok(n)) => (o, n),
        (_, Err(e)) | (Err(e), _) => {
            return refuse(
                ctx,
                req,
                422,
                &json!({ "error": "the program would not compile with this value. Nothing was changed.", "problems": e, "changed": false }),
                &format!("{label} failed: does not compile; nothing was changed"),
                note,
            );
        }
    };
    let before = carry::names(&old);
    let after: Vec<String> = new.iter().map(|m| m.name.clone()).collect();
    if record(
        ctx,
        req,
        202,
        &format!("{label}: param change by {who}; applying"),
        note,
    )
    .is_none()
    {
        return audit_full();
    }
    let (catalog, carried) = match appr.swap.run(new, target.clone()) {
        Ok(s) => (s.catalog, s.carry),
        Err(e) => {
            let why = format!("the box did not take the change ({e}). Nothing was changed.");
            let _ = record(ctx, req, 409, &format!("{label} failed: {why}"), note);
            return Response::json(409, &err(&why));
        }
    };
    let m = Meta {
        author: who.to_string(),
        prompt: String::new(),
        approver: Some(who.to_string()),
        time_ms: i64::try_from(wall()).unwrap_or(i64::MAX).saturating_mul(1000),
    };
    let committed = {
        let store = ctx.box_.snapshots.as_ref().expect("checked above");
        let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
        store.commit(&target, &m)
    };
    if let Err(e) = committed {
        let back = swap_back(appr, ctx, old, &running, &running_drivers, false);
        let undone = match &back {
            Ok(()) => "the value was set back".to_string(),
            Err(e) => format!("SETTING IT BACK FAILED ({e}): the box runs the new value uncommitted"),
        };
        let why = format!("the box could not keep the change ({e}); {undone}");
        let _ = record(ctx, req, 500, &format!("{label} failed: {why}"), note);
        return Response::json(500, &json!({ "error": why, "changed": back.is_err() }));
    }
    {
        let _view = ctx.view.write().unwrap_or_else(PoisonError::into_inner);
        ctx.set_running(target, catalog);
    }
    let state = carry::describe(false, &before, &after, &carried);
    let _ = record(
        ctx,
        req,
        200,
        &format!(
            "{label}: applied (param) by {who}, {base} -> {content}; state: {}",
            state["summary"].as_str().unwrap_or_default()
        ),
        note,
    );
    answer["written"] = json!(true);
    answer["snapshot"] = json!(content.to_string());
    answer["previous"] = json!(base.to_string());
    Response::json(200, &answer)
}

/// The red requirement tests a project was deployed with, for an audit
/// line; empty when none is red.
fn red_note(red: &[String]) -> String {
    if red.is_empty() {
        String::new()
    } else {
        format!(
            "; deployed with {} requirement test(s) red: {}",
            red.len(),
            red.join("; ")
        )
    }
}

/// The commit failed after the box took the change: puts `running` back
/// (modules `old`, compiled from it), reloading its map and calendar too,
/// on the driver bytes it ran (`drivers`), if the change had reloaded them.
fn swap_back(
    appr: &Approval,
    ctx: &Ctx,
    old: Vec<crate::Module>,
    running: &ChangeSet,
    drivers: &Drivers,
    reloaded: bool,
) -> Result<(), String> {
    if !reloaded {
        return appr
            .swap
            .run(old, running.clone())
            .map(drop)
            .map_err(|e| e.to_string());
    }
    let layout = Layout::build_with(running.io_map.as_deref(), running.calendar.as_deref(), drivers)
        .map_err(|e| e.join("; "))?;
    let r = appr
        .swap
        .reload(old, running.clone(), layout)
        .map_err(|e| e.to_string())?;
    ctx.links_changed(&r.links);
    Ok(())
}

/// The project a step deploys, whose `drivers/` a map's `wasm:NAME` is
/// looked for in first; `None` for an apply or rollback (the running
/// project's, then).
const fn deploying(target: Target<'_>) -> Option<&str> {
    match target {
        Target::Project(name) => Some(name),
        Target::Proposal(_) | Target::Snapshot(_) => None,
    }
}

/// The table and calendar a step from `running` (whose links run on
/// `running_drivers`) to `target` loads, if it changes either or the
/// driver bytes the target map loads (`found`; a changed file reopens its
/// devices' links): `Ok(None)` when all are the running ones.
///
/// # Errors
/// What does not load, file by file: a driver file that will not, by
/// name.
fn reload_layout(
    running: &ChangeSet,
    target: &ChangeSet,
    running_drivers: &Drivers,
    found: &Found,
) -> Result<Option<Layout>, Vec<String>> {
    if running.io_map == target.io_map
        && running.calendar == target.calendar
        && *running_drivers == found.drivers
        && found.problems.is_empty()
    {
        return Ok(None);
    }
    crate::driver_dir::layout(target.io_map.as_deref(), target.calendar.as_deref(), found).map(Some)
}

/// The drivers a load found, for a response: by name, where from and the
/// SHA-256 of the bytes.
fn drivers_json(found: &Found) -> Json {
    found
        .drivers
        .iter()
        .map(|(n, b)| {
            let from = found.origin.get(n).map(ToString::to_string);
            (
                n.clone(),
                json!({ "from": from, "sha256": crate::driver_dir::sha256(b) }),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The table and recording the box runs now, which replays use: the
/// [`super::Plant`]'s at start, replaced by each reload.
#[derive(Debug, Clone)]
pub struct Shape {
    pub table: crate::SignalTable,
    pub record: Option<crate::record::RecordTap>,
}

/// The tier a step from `base` to `target` would be, against the driver
/// files as they are now (`deploying`: the project whose `drivers/` comes
/// first), for a draft's or a project check's JSON.
pub(super) fn tier_json(ctx: &Ctx, base: &ChangeSet, target: &ChangeSet, deploying: Option<&str>) -> Json {
    let found = ctx.sources(deploying).find_text(target.io_map.as_deref());
    let c: Class = classify_with(base, target, &ctx.running_drivers(), &found.drivers);
    let rule = ctx.approval.as_ref().map(|a| a.policy.rule(c.tier));
    json!({
        "tier": c.tier.as_str(),
        "reasons": c.reasons.iter().map(|(t, w)| json!({ "tier": t.as_str(), "why": w })).collect::<Vec<_>>(),
        "needs": rule.map(|r| json!({ "role": r.role.as_str(), "replay": r.replay })),
    })
}

/// The policy as the API serves it.
#[must_use]
pub fn policy_json(p: &Policy) -> Json {
    let rule = |t: Tier| {
        let r = p.rule(t);
        json!({ "role": r.role.as_str(), "replay": r.replay })
    };
    json!({
        "param": rule(Tier::Param),
        "logic": rule(Tier::Logic),
        "output-affecting": rule(Tier::OutputAffecting),
        "lockout": { "attempts": p.lockout.attempts, "first_s": p.lockout.first.as_secs() },
        "min_replay_s": p.min_replay.as_secs(),
        "text": p.render(),
    })
}
