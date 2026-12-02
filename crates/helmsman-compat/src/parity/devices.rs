//! The device journeys, on simulators only (the Moxa `E1200` sim, the `OpENer` container), never a bench device (docs/PARITY.md).
//!
//! `device-config` walks a device that uses the E1213 profile at 127.0.0.1
//! against the console simulator (`helmsman_devconf::moxa_e1200::sim`),
//! which `parity::check_with` starts and whose port it gives the box as
//! `--devconf-console-port`: the box uses that port for a console on
//! loopback only, so no unit on any network is asked.

use serde_json::{Value as Json, json};

use super::{COUNTER, Ctx, Journey, MAP, expect, wait_for};

/// This area's journeys; `None` is pending.
pub const JOURNEYS: &[(&str, Option<Journey>)] = &[
    ("devices", Some(devices)),
    ("device-config", Some(device_config)),
    ("device-profile", Some(device_profile)),
];

/// A Modbus TCP device at a loopback port nothing listens on: the link is
/// there and reports down, and no unit on any network is asked.
const DEVICE_LINE: &str = "device rio modbus-tcp 127.0.0.1:1 timeout_ms=200 poll_ms=50\n";

/// The E1213's profile, as a project carries it (its driver is `device:moxa-e1200`).
const E1213_PROFILE: &str = include_str!("../../../../docs/devices/moxa-iologik-e1213.device");

/// A small valid profile, as the agent would propose one.
const PROFILE: &str = "\
helmsman-device 1
vendor Parity
model Probe
kind remote-io
transport modbus-tcp unit=1
in  A bool modbus-tcp=di:0
out B bool modbus-tcp=coil:0
";

fn devices(c: &Ctx) -> Result<String, String> {
    let p = "parity-devices";
    expect(c, "POST", "/api/projects", Some(&json!({ "name": p })), 201)?;
    let map = format!("{DEVICE_LINE}{MAP}in  sensor bool rio di:0\n");
    for (file, text) in [("main.st", COUNTER), ("io.map", map.as_str())] {
        expect(
            c,
            "PUT",
            &format!("/api/projects/{p}/files/{file}"),
            Some(&json!({ "text": text })),
            200,
        )?;
    }
    let check = expect(
        c,
        "POST",
        &format!("/api/projects/{p}/check"),
        Some(&json!({})),
        200,
    )?;
    if check["ok"] != true {
        return Err(format!("check of a map naming a device: {check}"));
    }
    let r = expect(
        c,
        "POST",
        &format!("/api/projects/{p}/replay"),
        Some(&json!({})),
        201,
    )?;
    let n = r["replay"]
        .as_u64()
        .ok_or_else(|| format!("replay: no number in {r}"))?;
    expect(
        c,
        "POST",
        &format!("/api/projects/{p}/deploy"),
        Some(&json!({ "replay": n })),
        200,
    )?;
    wait_for("the project running", || {
        Ok(expect(c, "GET", "/api/running", None, 200)?["project"] == p)
    })?;

    // The link: listed by name, with a state (this one is down: nothing
    // listens at its address; the box says why in `error`).
    let mut seen = Json::Null;
    wait_for("the device listed", || {
        let list = expect(c, "GET", "/api/devices", None, 200)?;
        let found = list
            .as_array()
            .or_else(|| list["devices"].as_array())
            .and_then(|l| l.iter().find(|d| d["name"] == "rio" || d["id"] == "rio"))
            .cloned();
        Ok(found.is_some_and(|d| {
            seen = d;
            true
        }))
    })?;
    if !matches!(seen["state"].as_str(), Some("up" | "down" | "unknown")) {
        return Err(format!("GET /api/devices: rio has no link state: {seen}"));
    }

    // The running map names the device and the signal wired to it.
    let map_back = expect(c, "GET", "/api/io_map", None, 200)?;
    let text = map_back["text"]
        .as_str()
        .map_or_else(|| map_back.to_string(), str::to_string);
    if !text.contains("device rio") || !text.contains("sensor") {
        return Err(format!("GET /api/io_map is not the deployed map: {map_back}"));
    }

    // The adapter answers; the DHCP server is off on a box started without
    // one (404), and on otherwise (200): either way it answers in JSON.
    let adapter = expect(c, "GET", "/api/adapter", None, 200)?;
    if adapter["protocol"].is_null() {
        return Err(format!("GET /api/adapter: no protocol: {adapter}"));
    }
    let (st, dhcp) = crate::client::call(&c.url, "GET", "/api/dhcp", Some(&c.session), None)?;
    if st != 200 && st != 404 {
        return Err(format!("GET /api/dhcp: {st} {dhcp}"));
    }
    Ok(format!(
        "rio listed ({seen}); running map names it; adapter {adapter}; dhcp {st}"
    ))
}

fn device_profile(c: &Ctx) -> Result<String, String> {
    let p = "parity-profile";
    expect(c, "POST", "/api/projects", Some(&json!({ "name": p })), 201)?;
    let held = expect(
        c,
        "POST",
        "/api/device-profile/proposal",
        Some(&json!({ "name": "parity-probe", "text": PROFILE, "summary": "from the parity journey" })),
        201,
    )?;
    let id = held["id"]
        .as_u64()
        .ok_or_else(|| format!("POST proposal: no id in {held}"))?;
    let pending = expect(c, "GET", "/api/device-profile/proposal", None, 200)?;
    if pending["id"] != id || pending["name"] != "parity-probe" {
        return Err(format!("GET proposal is not the one held: {pending}"));
    }
    let saved = expect(
        c,
        "POST",
        "/api/device-profile/proposal/accept",
        Some(&json!({ "id": id, "project": p })),
        201,
    )?;
    if saved["file"] != "parity-probe.device" {
        return Err(format!("accept: wrong file in {saved}"));
    }
    let file = expect(
        c,
        "GET",
        &format!("/api/projects/{p}/files/parity-probe.device"),
        None,
        200,
    )?;
    if !file.to_string().contains("model Probe") {
        return Err(format!("the saved profile is not the proposed text: {file}"));
    }
    // Publishing goes through the answer service. A box with none refuses;
    // a file that is not in the project is refused on any box, so a box
    // that has a relay is never asked to open a pull request here.
    let (st, why) = crate::client::call(
        &c.url,
        "POST",
        "/api/device-profile/publish",
        Some(&c.session),
        Some(&json!({ "project": p, "file": "parity-absent.device" })),
    )?;
    if !(400..500).contains(&st) {
        return Err(format!("publish of a file the project lacks: {st} {why}"));
    }
    Ok(format!(
        "proposed, held, saved as parity-probe.device; publish refused ({st})"
    ))
}

/// Reads, sets, snapshots and reads again the settings of the console
/// simulator the box was started to reach.
fn device_config(c: &Ctx) -> Result<String, String> {
    let p = "parity-config";
    expect(c, "POST", "/api/projects", Some(&json!({ "name": p })), 201)?;
    let map = format!("device moxa device:moxa-e1200 127.0.0.1:1 enip-io.port=1 modbus-tcp.port=1\n{MAP}");
    for (file, text) in [
        ("main.st", COUNTER),
        ("moxa-e1200.device", E1213_PROFILE),
        ("io.map", map.as_str()),
    ] {
        expect(
            c,
            "PUT",
            &format!("/api/projects/{p}/files/{file}"),
            Some(&json!({ "text": text })),
            200,
        )?;
    }
    let r = expect(
        c,
        "POST",
        &format!("/api/projects/{p}/replay"),
        Some(&json!({})),
        201,
    )?;
    let n = r["replay"]
        .as_u64()
        .ok_or_else(|| format!("replay: no number in {r}"))?;
    expect(
        c,
        "POST",
        &format!("/api/projects/{p}/deploy"),
        Some(&json!({ "replay": n })),
        200,
    )?;
    wait_for("the project running", || {
        Ok(expect(c, "GET", "/api/running", None, 200)?["project"] == p)
    })?;

    let read = expect(c, "GET", "/api/devices/moxa/config", None, 200)?;
    if read["facts"]["firmware"] != "V3.1" {
        return Err(format!("read: firmware is not V3.1: {}", read["facts"]));
    }

    // Staged, and not restarted: the unit keeps running as it was.
    let set = expect(
        c,
        "POST",
        "/api/devices/moxa/config/set",
        Some(&json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "parity" } })),
        200,
    )?;
    let staged = expect(c, "GET", "/api/devices/moxa/config", None, 200)?;
    if !staged["export"]
        .as_str()
        .is_some_and(|e| e.contains("MOD_LOC=parity"))
    {
        return Err(format!("set: MOD_LOC=parity is not in the export: {set}"));
    }

    let snap = expect(
        c,
        "POST",
        "/api/devices/moxa/config/snapshot",
        Some(&json!({})),
        200,
    )?;
    let saved = expect(
        c,
        "GET",
        &format!("/api/projects/{p}/files/moxa.devconf"),
        None,
        200,
    )?;
    if !saved.to_string().contains("MOD_LOC=parity") {
        return Err(format!("moxa.devconf does not hold the value: {snap}"));
    }
    let again = expect(c, "GET", "/api/devices/moxa/config", None, 200)?;
    let drift = &again["drift"];
    let none = |k: &str| drift[k].as_array().is_some_and(Vec::is_empty);
    if !(none("changed") && none("added") && none("removed")) {
        return Err(format!("drift after a snapshot: {drift}"));
    }
    Ok(
        "read 127.0.0.1 (firmware V3.1); MOD_LOC=parity staged, snapshot saved in moxa.devconf; no drift"
            .into(),
    )
}
