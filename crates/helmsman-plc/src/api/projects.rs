//! The project routes ([`crate::project`]): the editor's files on the box,
//! and deploying one project.
//!
//! ```text
//! GET    /api/projects                        every project, and which runs
//! POST   /api/projects                        engineer: {name} a new empty project, or {name, from} a copy
//! GET    /api/projects/{p}                    its files: name, bytes, version (SHA-256)
//! DELETE /api/projects/{p}                    engineer: delete it (never the running one)
//! POST   /api/projects/{p}/rename             engineer: {to}
//! GET    /api/projects/{p}/files/{f}          {name, text, version}
//! PUT    /api/projects/{p}/files/{f}          engineer: {text, version?, page?, what?}: save (a draft); version = what was read, null = new; what = what was asked (the revision's description)
//! DELETE /api/projects/{p}/files/{f}          engineer
//! POST   /api/projects/{p}/check              token or session: build it as a deploy would; nothing changes
//! POST   /api/projects/{p}/tests              token or session: run its requirement tests (test_*.st) in the simulation; nothing changes
//! POST   /api/projects/{p}/requirements       engineer: {text, name?}: one requirement; the agent writes its test (an event stream, see [`super::requirements`])
//! POST   /api/projects/{p}/replay             engineer: {io_map?}: sim replay of deploying it (evidence a deploy can cite); io_map is a map text used for this replay in place of the project's own io.map, never stored (a text no io.map may hold: 422; a body that is not an object with io_map and replay only: 400); the 201 has io_map_sha256 of the map text replayed (null: the project has none) and, with a given map, stand_ins, recorded_inputs and every_module_ran
//! POST   /api/projects/{p}/deploy             engineer: {replay?}: tests, build, apply through the approval policy, commit, hot-swap; a red test is named in the answer (`red`) and the audit trail, and refuses nothing; a blocking lint (`helmsman_iec::lint`) that no pragma overrides refuses it (422, `held`), and an override's reason goes to the audit trail
//! GET    /api/projects/{p}/zip                the project as a .zip
//! POST   /api/projects/{p}/zip[?replace=true] engineer: a .zip as project p (new, or in place of it)
//! POST   /api/projects/{p}/import?file=F[&replace=true]   (.st, .xml, .L5X as ST; .eds kept as NAME.eds)
//!                                             engineer: one file into p: F.st as it is, F.xml (PLCopen) lowered to F.st
//! GET    /api/projects/{p}/history            its revisions, oldest first: n, at_ms, by, what, page, files
//! GET    /api/projects/{p}/history/{n}        one revision: the files' text, and the Agent page if one
//! POST   /api/projects/{p}/history/{n}/restore engineer: the project's files back to revision n (a new revision)
//! GET    /api/running                         which project was deployed last, and whether it is what runs
//! ```
//!
//! **History.** Every save (`PUT .../files/{f}`, which may carry `page`,
//! the Agent page the change came from), upload, import and restore
//! writes a revision ([`crate::project::history`]): the files as they are
//! after it, who (the session's label), when, what. Deploys keep
//! snapshotting into the store as before.
//!
//! **The engineer gate.** Every route that writes (create, copy, rename,
//! delete, save, upload, import, replay, deploy) needs a login session
//! whose role is engineer or above: an account's, or (on a box without
//! accounts) the engineer's role-PIN session. The box token alone is a
//! machine's and never edits a project (403), so the agent can draft
//! proposals but not touch the editor's files. Reads follow the API's
//! read rule (open, like every `GET`). Deploy goes through the same
//! approval path as an apply ([`super::approve`]): the policy's rule for
//! the change's tier (role, and a sim replay where the policy wants one),
//! compile, swap between scans, commit; a deploy that does not build
//! changes nothing. Every call is audited.

use std::fmt::Write as _;

use helmsman_iec::{ImageSizes, spec};
use serde_json::{Value as Json, json};

use super::approve::{self, Approval, Target};
use super::{Ctx, Request, Response, audit, audit_full, audited, clean, is_json};
use crate::policy::Role;
use crate::project::build::{self, Built, Shape};
use crate::project::check;
use crate::project::{self, FileKind, Files, Projects, Refusal, Running};
use crate::store::SnapshotId;

fn store(ctx: &Ctx) -> Result<&Projects, Response> {
    ctx.projects
        .as_ref()
        .ok_or_else(|| Response::error(404, "no projects on this box (--projects)"))
}

fn refusal(r: &Refusal) -> Response {
    Response::error(r.status, &r.why)
}

fn running_json(ctx: &Ctx, p: &Projects) -> Json {
    let now = ctx.running().map(|cs| cs.id().to_string());
    match p.running() {
        Some(Running { name, snapshot }) => json!({
            "project": name,
            "snapshot": snapshot,
            "running": now,
            "current": now.as_deref() == Some(snapshot.as_str()),
        }),
        None => json!({ "project": null, "snapshot": null, "running": now, "current": false }),
    }
}

/// The `GET` routes under `/api/projects` and `/api/running`.
pub(super) fn get(ctx: &Ctx, rest: &[&str]) -> Response {
    let p = match store(ctx) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let current = p.running().map(|r| r.name);
    match rest {
        ["running"] => Response::json(200, &running_json(ctx, p)),
        ["projects"] => match p.list() {
            Ok(names) => Response::json(
                200,
                &json!({
                    "projects": names.iter().map(|n| json!({
                        "name": n,
                        "running": current.as_deref() == Some(n.as_str()),
                    })).collect::<Vec<_>>(),
                    "running": running_json(ctx, p),
                    // How a project made now would be checked: the same
                    // settings every project's own answer reports.
                    "tests": tests_json(&test_settings(ctx)),
                }),
            ),
            Err(r) => refusal(&r),
        },
        ["projects", name] => match p.files(name).and_then(|f| Ok((f, p.drivers(name)?))) {
            Ok((files, drivers)) => Response::json(
                200,
                &json!({
                    "name": name,
                    "running": current.as_deref() == Some(*name),
                    "files": files.iter().map(|f| json!({
                        "name": f.name, "bytes": f.bytes, "version": f.version,
                    })).collect::<Vec<_>>(),
                    "drivers": drivers.iter().map(|(n, b)| json!({
                        "name": n, "bytes": b.len(), "sha256": project::version(b),
                    })).collect::<Vec<_>>(),
                    "tests": tests_json(&test_settings(ctx)),
                }),
            ),
            Err(r) => refusal(&r),
        },
        ["projects", name, "files", file] => match p.file(name, file) {
            Ok(text) => Response::json(
                200,
                &json!({ "name": file, "version": project::version(text.as_bytes()), "text": text }),
            ),
            Err(r) => refusal(&r),
        },
        // A project that is not there has no history to list (404), while
        // one that is has an empty one.
        ["projects", name, "history"] if p.folder(name).is_none() => Response::error(404, "no such project"),
        ["projects", name, "history"] => match p.history().list(name) {
            Ok(list) => Response::json(
                200,
                &json!({ "revisions": list.iter().map(project::history::Revision::json).collect::<Vec<_>>() }),
            ),
            Err(r) => refusal(&r),
        },
        ["projects", name, "history", _] if p.folder(name).is_none() => {
            Response::error(404, "no such project")
        }
        ["projects", name, "history", n] => match n.parse::<u32>().ok().map(|n| p.history().read(name, n)) {
            Some(Ok(r)) => Response::json(
                200,
                &json!({
                    "n": r.revision.n, "at_ms": r.revision.at_ms, "by": r.revision.by, "what": r.revision.what,
                    "page": r.page, "files": r.files.0,
                }),
            ),
            Some(Err(r)) => refusal(&r),
            None => Response::error(404, "no such revision"),
        },
        ["projects", name, "zip"] => match p.zip(name) {
            Ok(bytes) => Response {
                status: 200,
                content_type: "application/zip",
                headers: vec![(
                    "Content-Disposition",
                    format!("attachment; filename=\"{name}.zip\""),
                )],
                body: bytes,
            },
            Err(r) => refusal(&r),
        },
        _ => Response::error(404, "no such resource"),
    }
}

/// The methods a project path takes, for 405s.
pub(super) fn allowed(path: &[&str]) -> Option<&'static str> {
    match path {
        ["api", "projects"] | ["api", "projects", _, "zip"] => Some("GET, POST"),
        ["api", "projects", _] => Some("GET, DELETE"),
        ["api", "projects", _, "files", _] => Some("GET, PUT, DELETE"),
        [
            "api",
            "projects",
            _,
            "rename" | "check" | "tests" | "requirements" | "replay" | "deploy" | "import",
        ]
        | ["api", "projects", _, "history", _, "restore"] => Some("POST"),
        ["api", "running"] | ["api", "projects", _, "history"] | ["api", "projects", _, "history", _] => {
            Some("GET")
        }
        _ => None,
    }
}

/// Refused unless the call carries a login session of an engineer or
/// above.
pub(super) fn engineer(ctx: &Ctx, req: &Request, what: &str) -> Result<(), Response> {
    let why = match &req.session {
        Some(p) if p.role >= Role::Engineer => return Ok(()),
        Some(p) => format!("{what} needs an engineer login; this session is {}", p.label()),
        None => format!(
            "{what} needs an engineer login session (POST /api/login); the box token does not edit projects"
        ),
    };
    Err(audited(
        ctx,
        req,
        403,
        &json!({ "error": why }),
        &format!("{what}: refused, not an engineer"),
    ))
}

pub(super) fn json_body(req: &Request) -> Result<serde_json::Map<String, Json>, &'static str> {
    if !is_json(req) {
        return Err("Content-Type must be application/json");
    }
    match serde_json::from_slice(&req.body) {
        Ok(Json::Object(m)) => Ok(m),
        _ => Err("expected a JSON object"),
    }
}

/// Only these keys, each a string (or, with `nullable`, null).
fn keys(m: &serde_json::Map<String, Json>, allowed: &[&str]) -> Result<(), String> {
    for (k, v) in m {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("unknown field {:?}", clean(k)));
        }
        if !(v.is_string() || v.is_null() && k == "version") {
            return Err(format!("{k} must be a string"));
        }
    }
    Ok(())
}

fn query<'a>(req: &'a Request, key: &str) -> Option<&'a str> {
    req.query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn replace(req: &Request) -> Result<bool, &'static str> {
    match query(req, "replace") {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err("replace is true or false"),
    }
}

/// The non-`GET` routes under `/api/projects`; every outcome audited.
#[allow(clippy::too_many_lines)]
pub(super) fn mutate(req: &Request, ctx: &Ctx, rest: &[&str]) -> Response {
    let method = req.method.as_str();
    let what = match (method, rest) {
        ("POST", ["projects"]) => "create project".to_string(),
        (_, ["projects", name, ..]) => format!("project {}", clean(name)),
        _ => "projects".to_string(),
    };
    let Some(p) = &ctx.projects else {
        let r = Response::error(404, "no projects on this box (--projects)");
        return match audit(ctx, req, 404, &format!("{what}: no projects on this box")) {
            Some(_) => r,
            None => audit_full(),
        };
    };
    if let ("POST", ["projects", _, "check"]) = (method, rest) {
        return check(req, ctx, rest[1]);
    }
    if let ("POST", ["projects", _, "tests"]) = (method, rest) {
        return tests(req, ctx, rest[1]);
    }
    if let Err(r) = engineer(ctx, req, &what) {
        return r;
    }
    let done = |status: u16, body: Json, detail: String| audited(ctx, req, status, &body, &detail);
    let failed = |r: Refusal, detail: &str| {
        done(
            r.status,
            json!({ "error": r.why }),
            format!("{what}: {detail}: {}", r.why),
        )
    };
    match (method, rest) {
        ("POST", ["projects"]) => {
            let m = match json_body(req) {
                Ok(m) => m,
                Err(e) => return done(400, json!({ "error": e }), format!("{what}: malformed")),
            };
            if let Err(e) = keys(&m, &["name", "from"]) {
                return done(400, json!({ "error": e }), format!("{what}: malformed"));
            }
            let Some(name) = m.get("name").and_then(Json::as_str) else {
                return done(
                    400,
                    json!({ "error": "expected {name, from?}" }),
                    format!("{what}: no name"),
                );
            };
            let made = match m.get("from").and_then(Json::as_str) {
                Some(from) => p.copy(from, name),
                None => p.create(name),
            };
            match made {
                Ok(()) => done(
                    201,
                    json!({ "name": name }),
                    format!("project {}: created", clean(name)),
                ),
                Err(r) => failed(r, "not created"),
            }
        }
        ("DELETE", ["projects", name]) => match p.delete(name) {
            Ok(()) => done(200, json!({ "deleted": name }), format!("{what}: deleted")),
            Err(r) => failed(r, "not deleted"),
        },
        ("POST", ["projects", name, "rename"]) => {
            let to = json_body(req)
                .ok()
                .filter(|m| keys(m, &["to"]).is_ok())
                .and_then(|m| m.get("to").and_then(Json::as_str).map(str::to_string));
            let Some(to) = to else {
                return done(
                    400,
                    json!({ "error": "expected {to}" }),
                    format!("{what}: malformed rename"),
                );
            };
            match p.rename(name, &to) {
                Ok(()) => done(
                    200,
                    json!({ "name": to }),
                    format!("{what}: renamed to {}", clean(&to)),
                ),
                Err(r) => failed(r, "not renamed"),
            }
        }
        ("PUT", ["projects", name, "files", file]) => save(req, p, name, file, &done, &failed, &what),
        ("POST", ["projects", name, "history", n, "restore"]) => match n.parse::<u32>() {
            Ok(n) => match p.restore(name, n, &by(req)) {
                Ok(m) => done(
                    200,
                    json!({ "restored": n, "revision": m }),
                    format!("{what}: restored revision {n} (as revision {m})"),
                ),
                Err(r) => failed(r, &format!("revision {n} not restored")),
            },
            Err(_) => done(
                404,
                json!({ "error": "no such revision" }),
                format!("{what}: no such revision"),
            ),
        },
        ("DELETE", ["projects", name, "files", file]) => match p.remove(name, file) {
            Ok(()) => done(
                200,
                json!({ "deleted": file }),
                format!("{what}: file {} deleted", clean(file)),
            ),
            Err(r) => failed(r, "file not deleted"),
        },
        ("POST", ["projects", name, "zip"]) => upload(req, p, name, &done, &what),
        ("POST", ["projects", name, "import"]) => import(req, p, name, &done, &failed, &what),
        ("POST", ["projects", name, "replay"]) => approve::replay(req, ctx, Target::Project(name)),
        ("POST", ["projects", name, "deploy"]) => approve::apply(req, ctx, Target::Project(name)),
        (_, path) => {
            let full: Vec<&str> = std::iter::once("api").chain(path.iter().copied()).collect();
            match allowed(&full) {
                Some(allow) => {
                    let r = Response::error(405, "method not allowed").with("Allow", allow.into());
                    match audit(ctx, req, 405, "method not allowed") {
                        Some(_) => r,
                        None => audit_full(),
                    }
                }
                None => done(
                    404,
                    json!({ "error": "no such resource" }),
                    "no such resource".into(),
                ),
            }
        }
    }
}

fn save(
    req: &Request,
    p: &Projects,
    name: &str,
    file: &str,
    done: &dyn Fn(u16, Json, String) -> Response,
    failed: &dyn Fn(Refusal, &str) -> Response,
    what: &str,
) -> Response {
    let m = match json_body(req) {
        Ok(m) => m,
        Err(e) => return done(400, json!({ "error": e }), format!("{what}: malformed save")),
    };
    if let Err(e) = keys(&m, &["text", "version", "page", "what"]) {
        return done(400, json!({ "error": e }), format!("{what}: malformed save"));
    }
    let page = m.get("page").and_then(Json::as_str);
    let Some(text) = m.get("text").and_then(Json::as_str) else {
        return done(
            400,
            json!({ "error": "expected {text, version?}" }),
            format!("{what}: malformed save"),
        );
    };
    let if_match = m.get("version").map(Json::as_str);
    match p.save(name, file, text.as_bytes(), if_match) {
        Ok(version) => {
            // What was asked, when the page says (Nick, 2026-11-26); the
            // history makes it one line and cuts it.
            let asked = m
                .get("what")
                .and_then(Json::as_str)
                .filter(|w| !w.trim().is_empty());
            let event = match (page, asked) {
                (Some(_), Some(w)) => format!("Described: {w}"),
                (Some(_), None) => format!("took the described change into {file}"),
                (None, _) => format!("saved {file}"),
            };
            let revision = p.record_revision(name, &by(req), &event, page).ok();
            done(
                200,
                json!({ "name": file, "version": version, "bytes": text.len(), "revision": revision }),
                format!("{what}: file {} saved ({} bytes)", clean(file), text.len()),
            )
        }
        Err(r) => failed(r, &format!("file {} not saved", clean(file))),
    }
}

fn upload(
    req: &Request,
    p: &Projects,
    name: &str,
    done: &dyn Fn(u16, Json, String) -> Response,
    what: &str,
) -> Response {
    let zip_type = req.content_type.as_deref().is_some_and(|t| {
        matches!(
            t,
            "application/zip" | "application/x-zip-compressed" | "application/octet-stream"
        )
    });
    if !zip_type {
        return done(
            415,
            json!({ "error": "a project upload is application/zip" }),
            format!("{what}: upload not a zip"),
        );
    }
    let replace = match replace(req) {
        Ok(r) => r,
        Err(e) => return done(400, json!({ "error": e }), format!("{what}: malformed upload")),
    };
    let (files, drivers) = match project::zip::read(&req.body).and_then(project::from_zip_with_drivers) {
        Ok(f) => f,
        Err(e) => {
            return done(
                422,
                json!({ "error": format!("the archive is refused: {e}") }),
                format!("{what}: upload refused"),
            );
        }
    };
    match p.install_with(name, &files, &drivers, replace) {
        Ok(()) => {
            let _ = p.record_revision(name, &by(req), "uploaded a zip", None);
            done(
                if replace { 200 } else { 201 },
                json!({
                    "name": name,
                    "files": files.0.keys().collect::<Vec<_>>(),
                    "kept": files.kept().map(|(n, _)| n).collect::<Vec<_>>(),
                    "drivers": drivers.keys().collect::<Vec<_>>(),
                }),
                format!(
                    "{what}: uploaded ({} files, {} drivers)",
                    files.0.len(),
                    drivers.len()
                ),
            )
        }
        Err(r) => done(
            r.status,
            json!({ "error": r.why }),
            format!("{what}: upload not installed: {}", r.why),
        ),
    }
}

/// Who a change is recorded as: the session's label, else the box.
pub(super) fn by(req: &Request) -> String {
    req.session
        .as_ref()
        .map_or_else(|| "box".to_string(), crate::policy::account::Principal::label)
}

/// What a single uploaded file becomes: the file it goes in, its text,
/// and the `(PROGRAM, scan_ms)` an L5X's periodic tasks ask for.
type Imported = (String, String, Vec<(String, u32)>);

/// The ST a single uploaded file becomes, and the file it goes in.
fn imported(file: &str, body: &[u8]) -> Result<Imported, (u16, String)> {
    let lower = file.to_ascii_lowercase();
    let (stem, ext) = lower
        .rsplit_once('.')
        .map(|(s, e)| (&file[..s.len()], e))
        .ok_or((
            400,
            "file needs an extension: .st, .xml, .L5X or .eds".to_string(),
        ))?;
    if ext == "eds" {
        // A device's EDS: kept as the project's `NAME.eds` (its stem as a
        // slug) for the map's `eds=NAME.eds`; it must read as an EDS.
        let target = project::eds_file_name(file).ok_or((
            400,
            format!("{file}: nothing of the name survives as a slug (a-z 0-9 _ -)"),
        ))?;
        let text = project::check_text(body).map_err(|e| (422, format!("{file}: {e}")))?;
        #[cfg(feature = "enip-io")]
        helmsman_io::enip::check_eds(text).map_err(|e| (422, format!("{file} is not an EDS: {e}")))?;
        return Ok((target, text.to_string(), Vec::new()));
    }
    let target = format!("{stem}.st");
    if project::file_name(&target) != Some(FileKind::St) {
        return Err((
            400,
            "not a project file name (NAME.st, NAME 1 to 64 of A-Z a-z 0-9 _ -)".into(),
        ));
    }
    match ext {
        "st" => {
            let text = project::check_text(body).map_err(|e| (422, format!("{file}: {e}")))?;
            Ok((target, text.to_string(), Vec::new()))
        }
        "xml" => {
            let text = std::str::from_utf8(body).map_err(|_| (422, format!("{file}: not UTF-8")))?;
            let lowered = helmsman_iec::plcopen::lower(text).map_err(|diags| {
                let lines: Vec<String> = diags.iter().take(20).map(ToString::to_string).collect();
                (
                    422,
                    format!(
                        "{file} is not a PLCopen project this box reads: {}",
                        lines.join("; ")
                    ),
                )
            })?;
            Ok((target, lowered.st().to_string(), Vec::new()))
        }
        "l5x" => {
            // Ladder in the converted subset becomes ST; anything else
            // refuses the whole file, every problem with its rung.
            let text = std::str::from_utf8(body).map_err(|_| (422, format!("{file}: not UTF-8")))?;
            let converted = helmsman_iec::ladder::convert(text).map_err(|r| {
                let mut lines: Vec<String> = r.problems.iter().take(20).map(ToString::to_string).collect();
                if r.total > lines.len() {
                    lines.push(format!("and {} more", r.total - lines.len()));
                }
                (422, format!("{file} is not converted: {}", lines.join("; ")))
            })?;
            Ok((target, converted.st, converted.scans))
        }
        _ => Err((
            415,
            "import takes .st, .xml (PLCopen TC6), .L5X (Logix ladder) or .eds (a device's EDS)".into(),
        )),
    }
}

/// Writes an imported L5X's task rates into project.settings
/// ([`helmsman_project::settings::set_scans`]), only if the file is still
/// what was read. Whether it changed, and what the engineer should know:
/// a `scan_ms` kept, or why the file was not written (the `.st` is
/// imported either way).
fn import_scans(p: &Projects, name: &str, scans: &[(String, u32)]) -> (bool, Vec<String>) {
    if scans.is_empty() {
        return (false, Vec::new());
    }
    let current = match p.file(name, project::SETTINGS) {
        Ok(t) => Some(t),
        Err(r) if r.status == 404 => None,
        Err(r) => return (false, vec![format!("project.settings not read: {}", r.why)]),
    };
    let (text, mut notes) = helmsman_project::settings::set_scans(current.as_deref().unwrap_or(""), scans);
    if current.as_deref() == Some(text.as_str()) {
        return (false, notes);
    }
    let seen = current.as_deref().map(|t| project::version(t.as_bytes()));
    match p.save(name, project::SETTINGS, text.as_bytes(), Some(seen.as_deref())) {
        Ok(_) => (true, notes),
        Err(r) => {
            notes.push(format!(
                "project.settings not updated with the task rates: {}",
                r.why
            ));
            (false, notes)
        }
    }
}

fn import(
    req: &Request,
    p: &Projects,
    name: &str,
    done: &dyn Fn(u16, Json, String) -> Response,
    failed: &dyn Fn(Refusal, &str) -> Response,
    what: &str,
) -> Response {
    let Some(file) = query(req, "file") else {
        return done(
            400,
            json!({ "error": "import needs ?file=NAME.st, NAME.xml, NAME.L5X or NAME.eds" }),
            format!("{what}: import without a file name"),
        );
    };
    let replace = match replace(req) {
        Ok(r) => r,
        Err(e) => return done(400, json!({ "error": e }), format!("{what}: malformed import")),
    };
    let (target, text, scans) = match imported(file, &req.body) {
        Ok(x) => x,
        Err((status, e)) => {
            return done(status, json!({ "error": e }), format!("{what}: import refused"));
        }
    };
    let if_match = if replace { None } else { Some(None) };
    match p.save(name, &target, text.as_bytes(), if_match) {
        Ok(version) => {
            let (scanned, notes) = import_scans(p, name, &scans);
            let also = if scanned {
                " and its task rates in project.settings"
            } else {
                ""
            };
            let _ = p.record_revision(
                name,
                &by(req),
                &format!("imported {} as {target}{also}", clean(file)),
                None,
            );
            done(
                201,
                json!({ "name": target, "version": version, "bytes": text.len(), "notes": notes }),
                format!("{what}: imported {} as {target}{also}", clean(file)),
            )
        }
        Err(r) => failed(r, "import not saved"),
    }
}

/// `POST /api/projects/{p}/check`: what a deploy would build, its
/// modules, its tier against what runs and its `warnings` (which never
/// stop it), or every problem with its file and line. Nothing changes.
fn check(req: &Request, ctx: &Ctx, name: &str) -> Response {
    let what = format!("project {}", clean(name));
    match built(ctx, name) {
        Ok(b) => {
            let tier = ctx
                .running()
                .map(|r| approve::tier_json(ctx, &r, &b.change, Some(name)));
            let body = json!({
                "ok": true,
                "snapshot": b.change.id().to_string(),
                "modules": b.modules.iter().map(|m| json!({
                    "name": m.name, "file": m.file, "reads": m.reads, "drives": m.drives,
                })).collect::<Vec<_>>(),
                "approval": tier,
                "diagnostics": [],
                "warnings": diags_json(&b.problems, "warning"),
                "held": held(&b).iter().map(ToString::to_string).collect::<Vec<_>>(),
            });
            audited(ctx, req, 200, &body, &format!("{what}: checked, builds"))
        }
        Err((status, body, why)) => audited(ctx, req, status, &body, &format!("{what}: checked: {why}")),
    }
}

fn shape(appr: &Approval) -> Shape {
    Shape {
        defaults: appr.plant.defaults,
        i_len: appr.plant.i_len,
        q_len: appr.plant.q_len,
    }
}

/// How this box runs a project's requirement tests: its scan period and
/// image sizes (the simulation's defaults on a box with no approval path).
pub(super) fn test_settings(ctx: &Ctx) -> spec::Settings {
    match &ctx.approval {
        Some(appr) => check::test_settings(&shape(appr)),
        None => spec::Settings::new(ImageSizes { i: 32, q: 32, m: 256 }),
    }
}

/// How this box runs requirement tests, for a client that checks a change
/// the way the box will (the canvas's Agent): the scan period and the
/// image sizes, bytes.
fn tests_json(s: &spec::Settings) -> Json {
    json!({
        "scan_ms": u64::try_from(s.period.as_millis()).unwrap_or(u64::MAX),
        "i": s.sizes.i,
        "q": s.sizes.q,
        "m": s.sizes.m,
    })
}

/// Project `name`'s requirement tests, run (`helmsman_iec::spec`), or
/// why they could not be (the status, body and audit detail). `reuse`:
/// take the verdicts of a run of exactly these files at exactly these
/// settings from the last [`REUSE`], if there was one (`POST .../tests`
/// ran them just before a deploy); a run is deterministic in both, so
/// anything that differs runs them again.
fn run_tests(ctx: &Ctx, name: &str, reuse: bool) -> Result<Vec<spec::Verdict>, (u16, Json, String)> {
    let Some(p) = &ctx.projects else {
        return Err((
            404,
            json!({ "error": "no projects on this box (--projects)", "changed": false }),
            "no projects on this box".into(),
        ));
    };
    let files: Files = p.read(name).map_err(|r| {
        (
            r.status,
            json!({ "error": r.why, "changed": false }),
            r.why.clone(),
        )
    })?;
    let settings = test_settings(ctx);
    if reuse && let Some(v) = ctx.reuse_test_run(name, &files, settings, REUSE) {
        return Ok(v);
    }
    let verdicts = check::run_tests(&files, settings);
    ctx.keep_test_run(name, files, settings, verdicts.clone());
    Ok(verdicts)
}

/// How long a finished test run may stand in for a deploy's own.
const REUSE: std::time::Duration = std::time::Duration::from_secs(60);

/// One test's result. `state` is `passed`, `failed` or `untested` (no
/// test yet: the requirement is written down and nothing checks it; not
/// red). `passed` is kept for older clients: true only when green, so an
/// untested one reads `passed: false` there.
pub(super) fn verdict_json(v: &spec::Verdict) -> Json {
    json!({
        "file": v.file,
        "requirement": v.requirement,
        "state": v.state(),
        "passed": v.passed(),
        "why": v.why(),
        "scans": v.scans,
        "elapsed_ms": u64::try_from(v.elapsed.as_millis()).unwrap_or(u64::MAX),
    })
}

/// `POST /api/projects/{p}/tests`: every requirement test of the project,
/// green, red or untested, with why. `ok` and `red` count only the red
/// ones. Nothing changes.
fn tests(req: &Request, ctx: &Ctx, name: &str) -> Response {
    let what = format!("project {}", clean(name));
    match run_tests(ctx, name, false) {
        Ok(v) => {
            let red = spec::red(&v);
            let untested = v.iter().filter(|v| v.untested()).count();
            let body = json!({
                "ok": red.is_empty(),
                "tests": v.iter().map(verdict_json).collect::<Vec<_>>(),
                "red": red,
                "untested": untested,
            });
            let detail = format!(
                "{what}: {} test(s), {} red, {untested} untested",
                v.len(),
                red.len()
            );
            audited(ctx, req, 200, &body, &detail)
        }
        Err((status, body, why)) => audited(ctx, req, status, &body, &format!("{what}: tests: {why}")),
    }
}

/// The red requirement tests of project `name`, one line each, as a deploy
/// finds them. A red test never refuses a deploy (Nick, 2026-11-15: tests
/// warn): the lines go into the deploy's answer and the audit trail. `Err`
/// only when the project cannot be read.
pub(super) fn red_tests(ctx: &Ctx, name: &str) -> Result<Vec<String>, (u16, Json, String)> {
    Ok(spec::red(&run_tests(ctx, name, true)?))
}

/// Project `name` built against what runs: its change set, or the status,
/// body and audit detail of why not (422 with every diagnostic when it
/// does not compile).
pub(super) fn built(ctx: &Ctx, name: &str) -> Result<Built, (u16, Json, String)> {
    built_with(ctx, name, None)
}

/// [`built`], with `io_map` in place of the project's stored `io.map` when
/// it is given (a replay's own map: it is never stored).
pub(super) fn built_with(ctx: &Ctx, name: &str, io_map: Option<&str>) -> Result<Built, (u16, Json, String)> {
    let Some(p) = &ctx.projects else {
        return Err((
            404,
            json!({ "error": "no projects on this box (--projects)", "changed": false }),
            "no projects on this box".into(),
        ));
    };
    let Some(appr) = &ctx.approval else {
        return Err((
            501,
            json!({ "error": "this box has no approval path configured; nothing was changed", "changed": false }),
            "no approval path".into(),
        ));
    };
    let mut files: Files = p.read(name).map_err(|r| {
        (
            r.status,
            json!({ "error": r.why, "changed": false }),
            r.why.clone(),
        )
    })?;
    if let Some(text) = io_map {
        files
            .0
            .insert(helmsman_project::IO_MAP.to_string(), text.to_string());
    }
    let running = ctx.running();
    let (built, problems) = build::build_noted(name, &files, running.as_ref(), &shape(appr));
    built.map_err(|diags| {
        let n = diags.len();
        (
            422,
            json!({
                "error": "the project does not build",
                "changed": false,
                "diagnostics": diags_json(&diags, "error"),
                "warnings": diags_json(&problems, "warning"),
            }),
            format!("does not build ({n} problem(s))"),
        )
    })
}

/// A project's problems as the API lists them, each `file`, `line`,
/// `col`, `message` and a `severity`: `"error"` stops a build,
/// `"warning"` does not (a RETAIN that is not kept yet, a layout file
/// that does not read). A lint finding (`helmsman_iec::lint`) also has its
/// `id`, a `blocking` flag (a deploy refuses while one is set) and, when a
/// pragma overrides it, the `overridden` reason; a reader that does not
/// know them ignores them.
pub(super) fn diags_json(ds: &[build::Diag], severity: &str) -> Vec<Json> {
    ds.iter()
        .map(|d| {
            let mut j = json!({
                "file": d.file, "line": d.line, "col": d.col, "message": d.message,
                "severity": severity,
            });
            if let Some(id) = &d.id {
                j["id"] = json!(id);
                j["blocking"] = json!(d.blocking);
            }
            if let Some(r) = &d.overridden {
                j["overridden"] = json!(r);
            }
            j
        })
        .collect()
}

/// The lint findings that hold a deploy of a built project: blocking and
/// not overridden. Each as `file:line ID`.
pub(super) fn held(b: &Built) -> Vec<&build::Diag> {
    b.problems.iter().filter(|d| d.blocking).collect()
}

/// The overrides a deploy went out with, for the audit line: each lint id
/// at its file and line with the reason the pragma gave. The reason is
/// user text: [`clean`] escapes control characters and bounds it.
pub(super) fn override_note(b: &Built) -> String {
    let mut out = String::new();
    let mut n = 0;
    for d in &b.problems {
        if let (Some(id), Some(r)) = (&d.id, &d.overridden) {
            n += 1;
            let _ = write!(
                out,
                "; {id} at {}:{} overridden: \"{}\"",
                clean(&d.file),
                d.line,
                clean(r)
            );
        }
    }
    if n == 0 { String::new() } else { out }
}

/// After a deploy committed `snapshot`: records `name` as the running
/// project. What the response says about it.
pub(super) fn deployed(ctx: &Ctx, name: &str, snapshot: SnapshotId) -> Json {
    let Some(p) = &ctx.projects else {
        return Json::Null;
    };
    let r = Running {
        name: name.to_string(),
        snapshot: snapshot.to_string(),
    };
    match p.record(&r) {
        Ok(()) => json!({ "name": name, "recorded": true }),
        Err(e) => {
            (ctx.cfg.log)(&format!(
                "projects: deployed {name}, but the running-project record was not written: {}",
                e.kind()
            ));
            json!({ "name": name, "recorded": false })
        }
    }
}
