//! The API port is nodecore's API: what a page counts on besides the
//! program, and what this node says it cannot do.

use serde_json::{Value, json};

use crate::fixtures::{MAP, PRESS};
use crate::harness::{Start, TOKEN, find, wait};

/// http.rs:216-252 and 280-289: a page on another origin reads it.
#[test]
fn every_reply_is_one_a_page_on_another_origin_may_read() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for (method, path, status) in [
        ("GET", "/api/modules", 200),
        ("GET", "/api/nothing", 404),
        ("PUT", "/api/modules/press", 401),
        ("DELETE", "/api/modules", 405),
        ("OPTIONS", "/api/modules/press/stop", 204),
        ("OPTIONS", "/anything", 204),
    ] {
        let r = sim.ask(method, path, None, None, "");
        assert_eq!(r.status, status, "{method} {path}");
        for (name, value) in [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "GET, PUT, POST, OPTIONS"),
            (
                "access-control-allow-headers",
                "Authorization, Content-Type, X-Helmsman-Request",
            ),
            ("connection", "close"),
            ("cache-control", "no-store"),
        ] {
            assert_eq!(r.header(name), Some(value), "{method} {path}: {}", r.head);
        }
    }
}

/// router.rs:139-222, read through: each route a canvas reads answers in
/// nodecore's shape.
#[test]
fn the_nodes_reads_are_all_there() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let node = sim.get("/api/node");
    assert_eq!(node["version"], helmsman_nodecore::VERSION, "{node}");
    assert_eq!(node["program_bytes"], PRESS.len(), "{node}");
    assert!(node["board"].as_str().is_some_and(|b| !b.is_empty()), "{node}");
    let site = sim.get("/api/site");
    assert_eq!(site["self"]["kind"], "node", "{site}");
    assert_eq!(site["self"]["status"]["running"], 1, "{site}");
    assert_eq!(site["site"], "", "no site, so no beacon (node.rs:472)");
    for path in ["/", "/settings"] {
        let page = sim.ask("GET", path, None, None, "");
        assert_eq!(page.status, 200);
        assert_eq!(page.header("content-type"), Some("text/html; charset=utf-8"));
        assert!(!page.text().contains(TOKEN), "{}", page.text());
        assert!(page.text().contains("<b>press</b> running"), "{}", page.text());
    }
    for path in ["/api/modules/press/trace", "/api/traces/events", "/api/proposals"] {
        assert_eq!(sim.ask("GET", path, None, None, "").status, 404, "{path}");
    }
}

/// state.rs:194-196: a boot starts with no link and no address, and only
/// the report, ten seconds after the scan loop starts (node.rs:74 and
/// 711-719), sets them. So `GET /api/node` says the link is down for that
/// long to a client it has just answered. The address is then the settings'.
#[test]
fn the_link_and_the_address_come_up_with_the_first_report_of_each_boot() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let up = wait("the link to be up", || {
        let n = sim.get("/api/node");
        let early = n["uptime_ms"].as_u64().unwrap() < 10_000;
        if early {
            assert_eq!((&n["link"], &n["ip"]), (&json!("down"), &Value::Null), "{n}");
        }
        if n["link"] == "up" {
            Ok(n)
        } else {
            Err(n.to_string())
        }
    });
    assert_eq!(up["ip"], sim.get("/api/settings")["net"]["ip"], "{up}");
    sim.power_cycle();
    let n = sim.get("/api/node");
    if n["uptime_ms"].as_u64().unwrap() < 10_000 {
        assert_eq!((&n["link"], &n["ip"]), (&json!("down"), &Value::Null), "{n}");
    }
}

/// api.rs:274-312 and bind.rs:138-151: the map's places and its shares,
/// which are another controller's to write only when the program takes
/// them as inputs.
///
/// The node serves them on port 502, and says so; a stand-in says so too
/// and serves nothing (see `comms.rs`).
#[test]
fn the_map_comes_with_its_addresses_and_its_shares() {
    let map = format!("{MAP}share ask bool coil:1\n");
    let program = PRESS.replace("  trip : BOOL;", "  trip : BOOL;\n  ask : BOOL;");
    assert_ne!(program, PRESS);
    let sim = Start::with(&map, ("press", &program)).start();
    let j = sim.get("/api/io_map");
    assert_eq!((&j["snapshot"], &j["modbus_port"]), (&json!("node"), &json!(502)));
    assert_eq!(find(&j["image"], "tally")["address"], "%QW32");
    for (name, access, bound) in [
        ("lamp", "read", true),
        ("passes", "read", true),
        ("orphan", "read", false),
        ("ask", "read/write", true),
    ] {
        let s = find(&j["shares"], name);
        assert_eq!(
            (&s["access"], &s["bound"]),
            (&json!(access), &json!(bound)),
            "{s}"
        );
    }
    // node.rs:513-518 and 548-550: which are bound follows the program.
    sim.deploy("press", PRESS).expect(201);
    let s = find(&sim.get("/api/io_map")["shares"], "ask");
    assert_eq!(
        (&s["access"], &s["bound"]),
        (&json!("read"), &json!(false)),
        "{s}"
    );
}

/// api.rs:145-147 and router.rs:158-173: a node with no firmware half. The
/// token comes first, as on any write.
#[test]
fn it_says_it_cannot_update_its_firmware() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let body = json!({ "url": "http://127.0.0.1:1/x.bin", "sha256": "0".repeat(64) }).to_string();
    for (method, path) in [
        ("GET", "/api/firmware"),
        ("POST", "/api/firmware"),
        ("POST", "/api/firmware/confirm"),
    ] {
        let r = sim.ask(method, path, Some(TOKEN), Some("application/json"), &body);
        assert_eq!(
            r.expect(404)["error"],
            "this board cannot update its firmware over the network",
            "{method} {path}"
        );
    }
}

/// server.rs:164-179 and router.rs:716-727: settings that cannot be
/// written are 500 with the reason, change nothing and restart nothing.
/// The settings are read without the token (api.rs:412-424).
#[test]
fn it_says_it_cannot_save_settings_and_keeps_its_own() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let before = sim.get("/api/settings");
    assert_eq!(before["token_set"], true);
    let put = |body: &str| {
        sim.ask(
            "PUT",
            "/api/settings",
            Some(TOKEN),
            Some("application/json"),
            body,
        )
    };
    let j = put(r#"{"name":"press-9","token":"other","site":"line-a"}"#).expect(500);
    assert!(j["error"].as_str().is_some_and(|e| !e.is_empty()), "{j}");
    // What it would not have taken anyway is refused as ever.
    assert_eq!(put(r#"{"name":"has space"}"#).status, 422);
    assert_eq!(put("{").status, 400);
    let page = sim.ask(
        "POST",
        "/settings",
        None,
        Some("application/x-www-form-urlencoded"),
        &format!("name=press-9&token=other&auth={TOKEN}"),
    );
    assert_eq!(page.status, 500);
    assert!(page.text().contains("not saved"), "{}", page.text());
    sim.events().take(15);
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.get("/api/settings"), before);
    assert_eq!(
        sim.control("press", "stop").status,
        200,
        "the token is still its own"
    );
    assert_eq!(Start::default().start().get("/api/settings")["token_set"], false);
    assert_eq!(before["log_sink"], Value::Null, "it reports to no one");
}
