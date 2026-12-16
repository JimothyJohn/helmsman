//! What a broken, slow or hostile client can do to either port, and what a
//! restart does to the requests it catches.

use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};

use helmsman_nodecore::http::{MAX_BODY, MAX_HEAD};
use serde_json::{Value, json};

use crate::fixtures::{MAP, MAP_2, OTHER, PRESS, padded};
use crate::harness::{
    LIMIT, Sim, Start, TOKEN, escaped, find, read_reply, request, request_to, sha256, try_raw, wait, when,
};

/// Connects, sends `raw` and leaves the connection open.
fn hold(addr: SocketAddr, raw: &[u8]) -> TcpStream {
    let mut s = TcpStream::connect_timeout(&addr, LIMIT).unwrap();
    s.write_all(raw).unwrap();
    s
}

/// http.rs:95-154 and server.rs:97-109: each is answered and closed, and
/// the node goes on. Both ports read requests by the same bounds.
#[test]
fn malformed_and_oversized_requests_are_refused_on_both_ports() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let long_head = {
        let mut v = b"GET /api/node HTTP/1.1\r\nX: ".to_vec();
        v.resize(MAX_HEAD, b'a');
        v
    };
    let body_too_long = format!(
        "POST /faults HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    let cases: [(&[u8], u16); 11] = [
        (b"\r\n\r\n", 400),
        (b"nonsense\r\n\r\n", 400),
        (b"GET /api/node\r\n\r\n", 400),
        (b"GET api/node HTTP/1.1\r\n\r\n", 400),
        (b"GET /api/node SPDY/3\r\n\r\n", 400),
        (b"GET /\xff\xfe HTTP/1.1\r\n\r\n", 400),
        (b"GET /api/node HTTP/1.1\r\nno colon\r\n\r\n", 400),
        (b"PUT /x HTTP/1.1\r\nContent-Length: -1\r\n\r\n", 400),
        (
            b"PUT /x HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n",
            400,
        ),
        (&long_head, 431),
        (body_too_long.as_bytes(), 413),
    ];
    for addr in [sim.api, sim.control] {
        for (raw, status) in cases {
            let shown = String::from_utf8_lossy(&raw[..raw.len().min(50)]).into_owned();
            let r = try_raw(addr, raw).unwrap_or_else(|| panic!("no reply to {shown:?} at {addr}"));
            assert_eq!(r.status, status, "{shown:?} at {addr}");
            assert!(r.json()["error"].is_string(), "{shown:?}: {}", r.text());
        }
    }
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.get("/api/node")["program_bytes"], PRESS.len());
}

/// The biggest body nodecore reads (16 KiB) is read whole, in however many
/// pieces it comes.
#[test]
fn the_largest_body_is_read_in_pieces() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let source = padded(OTHER, MAX_BODY);
    let raw = request(
        "PUT",
        "/api/modules/other",
        Some(TOKEN),
        Some("text/plain"),
        source.as_bytes(),
    );
    let mut s = hold(sim.api, &raw[..7]);
    s.set_nodelay(true).unwrap();
    for piece in raw[7..].chunks(1500) {
        s.write_all(piece).unwrap();
    }
    let r = read_reply(&mut s).expect("a reply to a body in pieces");
    assert_eq!(r.status, 202, "it runs but does not fit its slot: {}", r.text());
    assert_eq!(sim.source("other"), source);
}

/// Bytes that are no request at all, thrown at both ports at once while
/// the program runs.
#[test]
fn garbage_on_both_ports_does_not_disturb_the_program() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    // A fixed sequence (xorshift), so a failure comes back.
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    let mut byte = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    };
    for round in 0..40 {
        let mut raw: Vec<u8> = (0..(round * 13) % 600).map(|_| byte()).collect();
        raw.extend_from_slice(b"\r\n\r\n");
        for addr in [sim.api, sim.control] {
            // It may be refused, or closed already: the node's connections
            // are few.
            let Ok(mut s) = TcpStream::connect_timeout(&addr, LIMIT) else {
                continue;
            };
            let _ = s.write_all(&raw);
            // Some say no more, some go without reading the answer.
            if round % 2 == 0 {
                let _ = s.shutdown(std::net::Shutdown::Write);
                let _ = read_reply(&mut s);
            }
        }
    }
    sim.wait_scans(20);
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.boots(), 1);
    wait("the API to answer", || {
        when(
            sim.attempt("GET", "/api/node", None, None, "").is_some(),
            "no reply",
        )
    });
}

/// server.rs:33 and 93-94: a client that stops part of the way through
/// holds its own connection and no other, and after five seconds without a
/// byte it is closed with no reply.
#[test]
fn a_slow_client_blocks_no_one_and_is_closed_unanswered() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let whole = request(
        "PUT",
        "/api/modules/other",
        Some(TOKEN),
        Some("text/plain"),
        OTHER.as_bytes(),
    );
    let slow = [
        hold(sim.api, b""),
        hold(sim.api, b"GET /api/mod"),
        hold(sim.api, &whole[..whole.len() - 1]),
    ];
    for path in ["/api/modules", "/api/signals", "/api/node"] {
        wait("a fourth client to be served", || {
            match sim.attempt("GET", path, None, None, "") {
                Some(r) => when(r.status == 200, r),
                None => Err(format!("no reply to {path}")),
            }
        });
    }
    for mut s in slow {
        let r = read_reply(&mut s);
        assert!(r.is_none(), "{r:?}");
    }
    assert_eq!(sim.state()["module"], "press", "half a deploy is no deploy");
    assert_eq!(sim.logged("PUT /api/modules/other null"), 0, "{:?}", sim.log());
}

#[test]
fn slow_clients_on_the_control_port_block_no_one() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let _held: Vec<TcpStream> = (0..16)
        .map(|k| {
            let raw: &[u8] = match k % 3 {
                0 => b"",
                1 => b"GET /sta",
                _ => b"POST /faults HTTP/1.1\r\nContent-Length: 40\r\n\r\n{",
            };
            hold(sim.control, raw)
        })
        .collect();
    assert_eq!(sim.boots(), 1);
    sim.power_cycle();
    // Round 3: no boot starts the program (node.rs:14-16).
    assert_eq!(sim.state()["run"], "stopped");
}

/// server.rs:39-45 and node.rs:449-454: four connections at a time, and a
/// values stream keeps its own for as long as the page is open. A fifth is
/// not queued: it gets no reply.
///
/// UNSAFE, as the firmware: with four pages open no one can be heard, a
/// stop included, until one closes.
#[test]
fn a_fifth_connection_gets_no_reply_until_one_closes() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let mut open: Vec<_> = (0..4)
        .map(|_| {
            let mut e = sim.events();
            e.next();
            e
        })
        .collect();
    let stop = request("POST", "/api/modules/press/stop", Some(TOKEN), None, b"");
    for _ in 0..3 {
        let r = try_raw(sim.api, &stop);
        assert!(r.is_none(), "{r:?}");
    }
    assert_eq!(sim.state()["run"], "running", "no stop got through");
    for e in &mut open {
        e.next();
    }
    open.pop();
    wait("the stop to get through", || match try_raw(sim.api, &stop) {
        Some(r) => when(r.status == 200, r),
        None => Err("no reply".into()),
    });
    assert_eq!(sim.state()["run"], "stopped");
}

/// Each write the node has, with a body that would be taken.
fn writes() -> Vec<(&'static str, &'static str, String)> {
    let put = |j: Value| j.to_string();
    vec![
        ("PUT", "/api/modules/press", OTHER.to_string()),
        ("PUT", "/api/modules/new", OTHER.to_string()),
        (
            "POST",
            "/api/deploy",
            put(json!({
                "name": "new",
                "source": OTHER,
                "io_map": MAP_2,
                "base_io_map_sha256": sha256(MAP),
            })),
        ),
        // No Stop: it needs no token (docs/EDGE.md, "A write over the
        // Skipper's own API"; Nick, 2026-12-13: Stop open, Run guarded),
        // which share_writes.rs holds.
        ("POST", "/api/modules/press/run", String::new()),
        ("POST", "/api/modules/press/restart", String::new()),
        ("PUT", "/api/signals/go", put(json!({ "value": true }))),
        (
            "PUT",
            "/api/time",
            put(json!({ "unix_ms": 1_800_000_000_000_u64 })),
        ),
        ("PUT", "/api/io_map", MAP_2.to_string()),
        ("POST", "/api/io_map/check", MAP_2.to_string()),
        ("PUT", "/api/settings", put(json!({ "name": "x" }))),
        ("POST", "/api/firmware", put(json!({ "url": "x" }))),
        ("POST", "/api/firmware/confirm", String::new()),
    ]
}

/// Nothing any write would do was done; the program is still `run`.
#[track_caller]
fn nothing_changed(sim: &Sim, run: &str) {
    if run == "running" {
        sim.wait_scans(20);
    }
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"]),
        (&json!(1), &json!("press"), &json!(run)),
        "{s}"
    );
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.signal("go")["value"], false);
    assert_eq!(sim.get("/api/node")["unix_ms"], Value::Null);
    assert_eq!(sim.get("/api/io_map/check")["state"], "none");
}

/// router.rs:109-133: every write needs the token, whole, as a bearer.
#[test]
fn every_write_needs_the_token() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let wrong = [
        String::new(),
        "Authorization: Bearer \r\n".into(),
        "Authorization: Bearer tok-7f3a91c3\r\n".into(),
        format!("Authorization: Bearer {}\r\n", &TOKEN[..TOKEN.len() - 1]),
        format!("Authorization: Bearer {TOKEN}x\r\n"),
        format!("Authorization: Bearer {}\r\n", TOKEN.to_uppercase()),
        format!("Authorization: Basic {TOKEN}\r\n"),
        format!("Authorization: {TOKEN}\r\n"),
        format!("Cookie: token={TOKEN}\r\n"),
    ];
    for (method, path, body) in writes() {
        for auth in &wrong {
            let raw = format!(
                "{method} {path} HTTP/1.1\r\n{auth}Content-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let r = try_raw(sim.api, raw.as_bytes()).unwrap_or_else(|| panic!("no reply to {method} {path}"));
            assert_eq!(r.status, 401, "{method} {path} with {auth:?}: {}", r.text());
            assert!(!r.text().contains(TOKEN), "{}", r.text());
        }
    }
    // The page's forms carry it as a field.
    for path in ["/settings", "/io_map"] {
        for body in ["name=x&map=y", "auth=&name=x", "auth=tok-7f3a91c3&name=x"] {
            let r = sim.ask("POST", path, None, None, body);
            assert_eq!(r.status, 401, "{path} {body}");
        }
    }
    nothing_changed(&sim, "running");
}

/// router.rs:121-127: a node with no token takes no write on its API that
/// needs one, not even with an empty one (a Stop and a shared value
/// need none: `share_writes.rs`). Round 3: it boots stopped, and with no token
/// nothing on the API can start it.
///
/// UNSAFE, as the firmware: its page's forms are let through
/// (router.rs:377-380), the map's as well as the settings'. Anyone who can
/// reach a node that has no token yet can save a map and restart it.
#[test]
fn a_node_with_no_token_refuses_the_api_but_its_forms_save_a_map() {
    let sim = Start {
        map: Some(MAP),
        program: Some(("press", PRESS)),
        ..Start::default()
    }
    .start();
    for (method, path, body) in writes() {
        for token in [None, Some(""), Some(TOKEN)] {
            let r = sim.ask(method, path, token, Some("text/plain"), &body);
            assert_eq!(r.status, 403, "{method} {path} with {token:?}: {}", r.text());
        }
    }
    nothing_changed(&sim, "stopped");

    let form = format!("map={}", escaped(MAP_2));
    let post = || sim.ask("POST", "/io_map", None, None, &form);
    assert_eq!(post().status, 303);
    assert_eq!(sim.wait_checked()["may_save"], true);
    assert_eq!(post().header("location"), Some("/settings?map_saved"));
    sim.wait_boot(2);
    assert_eq!(sim.map_text(), MAP_2);
}

/// A page or a box that reaches the API port finds a node and nothing
/// else, and the control port is no second API. Its replies are not for a
/// web page to read: it has no token.
#[test]
fn neither_port_serves_the_others_routes() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let fault = r#"{"step":"deploy","mode":"drop","times":9}"#;
    for (method, path, body) in [
        ("GET", "/state", ""),
        ("GET", "/log", ""),
        ("GET", "/outputs", ""),
        ("POST", "/faults", fault),
        ("DELETE", "/faults", ""),
        ("POST", "/power-cycle", ""),
        ("GET", "/scan", ""),
        ("POST", "/scan", r#"{"hold":"take"}"#),
        ("POST", "/devices", r#"{"name":"rio","answer":"down"}"#),
        ("DELETE", "/devices", ""),
        ("GET", "/api/state", ""),
        ("GET", "/api/log", ""),
        ("POST", "/api/faults", fault),
        ("POST", "/api/power-cycle", ""),
    ] {
        let r = sim.ask(method, path, Some(TOKEN), Some("application/json"), body);
        assert!(
            matches!(r.status, 404 | 405),
            "{method} {path} on the API: {} {}",
            r.status,
            r.text()
        );
    }
    assert_eq!(sim.boots(), 1);
    assert_eq!(find(&sim.get("/api/devices"), "rio")["state"], "up");
    assert_eq!(sim.deploy("press", PRESS).status, 201, "no fault was armed");

    for (method, path) in [
        ("GET", "/api/modules"),
        ("GET", "/api/node"),
        ("POST", "/api/modules/press/stop"),
        ("GET", "/"),
        ("GET", "/faults"),
        ("GET", "/power-cycle"),
        ("POST", "/state"),
        ("DELETE", "/log"),
        ("GET", "/../state"),
    ] {
        let host = sim.control.to_string();
        let r = try_raw(
            sim.control,
            &request_to(&host, method, path, Some(TOKEN), None, b""),
        )
        .unwrap_or_else(|| panic!("no reply to {method} {path} on the control port"));
        assert!(
            matches!(r.status, 404 | 405),
            "{method} {path} on the control port: {} {}",
            r.status,
            r.text()
        );
    }
    for path in ["/state", "/log", "/outputs"] {
        let r = sim.ctl("GET", path, "");
        assert_eq!(
            r.header("access-control-allow-origin"),
            None,
            "{path}: {}",
            r.head
        );
    }
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.state()["run"], "running");
}

/// A node that is restarting is not there: a deploy gets no reply and
/// leaves nothing behind.
#[test]
fn a_deploy_while_the_node_restarts_is_not_answered_and_not_done() {
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(5000).start();
    sim.cut_power();
    let r = sim.attempt(
        "PUT",
        "/api/modules/other",
        Some(TOKEN),
        Some("text/plain"),
        OTHER,
    );
    assert!(r.is_none(), "{r:?}");
    sim.wait_boot(2);
    assert_eq!(sim.state()["module"], "press");
    assert_eq!(sim.source("press"), PRESS);
    assert!(sim.log().iter().all(|l| !l.starts_with("PUT")), "{:?}", sim.log());
    assert_eq!(sim.deploy("other", OTHER).status, 201);
}

/// A restart ends every connection: a values stream, a request half sent
/// and one that waits for its reply. None of them carries on into the next
/// boot, and the request that was half there is not done there either.
#[test]
fn a_restart_ends_every_open_connection() {
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(1000).start_running();
    let mut stream = sim.events();
    let before = stream.take(3).pop().unwrap();
    sim.fault(&json!({ "step": "control", "mode": "delay", "ms": 600_000 }));
    let api = sim.api;
    let waiting = std::thread::spawn(move || {
        try_raw(
            api,
            &request("POST", "/api/modules/press/stop", Some(TOKEN), None, b""),
        )
    });
    sim.wait_run("stopped");
    let raw = request(
        "PUT",
        "/api/modules/other",
        Some(TOKEN),
        Some("text/plain"),
        OTHER.as_bytes(),
    );
    let (first, rest) = raw.split_at(raw.len() - 20);
    let mut half = hold(sim.api, first);

    sim.cut_power();
    let _ = half.write_all(rest);
    stream.wait_end();
    let r = read_reply(&mut half);
    assert!(r.is_none(), "{r:?}");
    let r = waiting.join().unwrap();
    assert!(r.is_none(), "{r:?}");
    sim.wait_boot(2);
    // Round 3: it comes back stopped.
    assert_eq!(sim.wait_run("stopped")["module"], "press");
    assert_eq!(sim.logged("POST /api/modules/press/stop null"), 1);
    assert!(
        sim.log()
            .iter()
            .all(|l| !l.starts_with("PUT") || l.ends_with("null")),
        "{:?}",
        sim.log()
    );
    // A new stream starts a new count (state.rs:162-163, node.rs:684-685).
    let after = sim.events().next();
    assert!(
        after["seq"].as_u64().is_some() && after["at_ms"].as_u64().is_some(),
        "{before} then {after}"
    );
    sim.run("press");
    sim.wait_scans(10);
}

/// Power cuts on top of each other, and in the middle of deploys: the node
/// comes back each time, and with one whole program (the two flash slots
/// of nodecore program.rs:1-6 are there for this). Round 3: it comes back
/// stopped, until the next deploy runs one.
#[test]
fn power_cuts_in_the_middle_of_deploys_leave_a_whole_program() {
    let a = padded(PRESS, 3000);
    let b = padded(OTHER, 3000);
    let sim = Start::with(MAP, ("a", &a)).reboot_ms(20).start();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let (sim, a, b, done) = (&sim, &a, &b, &done);
        let deployer = s.spawn(move || {
            let mut kept = 0;
            while !done.load(Ordering::Relaxed) {
                for (name, source) in [("b", b), ("a", a)] {
                    let path = format!("/api/modules/{name}");
                    let r = sim.attempt("PUT", &path, Some(TOKEN), None, source);
                    kept += u32::from(r.is_some_and(|r| r.status == 201));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            kept
        });
        for _ in 0..6 {
            let n = sim.boots();
            sim.cut_power();
            // A second cut while it is down may be taken or refused.
            let again = sim.ctl("POST", "/power-cycle", "");
            assert!(matches!(again.status, 200 | 409), "{}", again.text());
            // The program the next boot loaded, read from that boot's own
            // API once it serves it (a count past the cut alone may still
            // come with the boot that was cut).
            let name = wait("a program after the cut", || {
                when(sim.boots() > n, ())?;
                let r = sim
                    .attempt("GET", "/api/modules", None, None, "")
                    .ok_or("no reply from the API")?;
                when(r.status == 200, r.status)?;
                let names: Vec<String> = r
                    .json()
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m["name"].as_str().map(String::from))
                    .collect();
                match names.as_slice() {
                    [one] => Ok(one.clone()),
                    _ => Err(format!("modules {names:?}")),
                }
            });
            assert!(name == "a" || name == "b", "{name:?}");
            for (name, source) in [("a", a), ("b", b)] {
                let path = format!("/api/modules/{name}");
                match sim.attempt("GET", &path, None, None, "") {
                    Some(r) if r.status == 200 => {
                        assert_eq!(r.json()["source"].as_str(), Some(source.as_str()), "{name}");
                    }
                    Some(r) => assert_eq!(r.status, 404, "{}", r.text()),
                    None => {}
                }
            }
        }
        done.store(true, Ordering::Relaxed);
        assert!(
            deployer.join().unwrap() > 0,
            "no deploy got through between the cuts"
        );
    });
    sim.power_cycle();
    let name = sim.state()["module"].as_str().unwrap_or_default().to_string();
    assert_eq!(sim.source(&name), if name == "a" { a } else { b }, "{name}");
}
