//! The comms check, the device links, and that neither ever leaves the
//! machine.

use std::net::TcpListener;

use helmsman_nodecore::check::off_subnet;
use helmsman_nodecore::settings::Settings;
use serde_json::{Value, json};

use crate::fixtures::{MAP, MAP_2, MAP_BAD, MAP_SIM, PRESS};
use crate::harness::{Sim, Start, find, wait, when};

fn rows(check: &Value) -> Vec<(String, String)> {
    check["devices"]
        .as_array()
        .unwrap_or_else(|| panic!("no devices in {check}"))
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap_or("?").to_string(),
                r["state"].as_str().unwrap_or("?").to_string(),
            )
        })
        .collect()
}

fn row(name: &str, state: &str) -> (String, String) {
    (name.into(), state.into())
}

/// server.rs:186-205: the record is there before the reply, running, and
/// the devices are asked in the map's order (check.rs:56-67). While it
/// runs, another check and a save are refused (router.rs:501-506 and
/// nodecore check.rs:176-182). Once every device has answered the map may
/// be saved, that text and no other.
#[test]
fn a_check_is_accepted_then_running_then_done() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let none = sim.get("/api/io_map/check");
    assert_eq!(
        (&none["state"], &none["devices"]),
        (&json!("none"), &json!([])),
        "{none}"
    );

    sim.device(&json!({ "name": "spare", "answer": "hold" }));
    let r = sim.start_check(MAP);
    assert_eq!(r.expect(202)["checking"], true);
    let running = sim.get("/api/io_map/check");
    assert_eq!(
        (&running["state"], &running["text"], &running["may_save"]),
        (&json!("running"), &json!(MAP), &json!(false)),
        "{running}"
    );
    wait("rio to answer while spare is held", || {
        let c = sim.get("/api/io_map/check");
        when(
            c["state"] == "running" && rows(&c) == [row("rio", "answered"), row("spare", "waiting")],
            c,
        )
    });
    let busy = sim.start_check(MAP_2);
    assert_eq!(busy.status, 409, "{}", busy.text());
    let early = sim.put_map(MAP).expect(409);
    assert!(
        early["error"].as_str().unwrap().contains("still running"),
        "{early}"
    );
    assert_eq!(early["check"]["state"], "running");
    assert_eq!(sim.put_map(MAP_2).status, 409);

    sim.device(&json!({ "name": "spare", "answer": "up" }));
    let done = sim.wait_checked();
    assert_eq!(rows(&done), [row("rio", "answered"), row("spare", "answered")]);
    assert_eq!(
        (&done["passed"], &done["may_save"], &done["text"]),
        (&json!(true), &json!(true), &json!(MAP)),
        "{done}"
    );
    for d in done["devices"].as_array().unwrap() {
        assert!(d["ms"].is_u64() && d["error"].is_null(), "{d}");
    }
    assert_eq!(done["devices"][0]["address"], "192.168.254.60:502");
    let other = sim.put_map(MAP_2).expect(409);
    assert!(
        other["error"].as_str().unwrap().contains("not been checked"),
        "{other}"
    );
    assert_eq!(sim.boots(), 1, "a check restarts nothing");
}

/// check.rs:56-68: a device that does not answer fails the check with its
/// reason, and the ones after it are still asked. The save is refused
/// naming it (nodecore check.rs:94-98) until a check has passed.
#[test]
fn a_device_that_does_not_answer_fails_the_check_and_blocks_the_save() {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    sim.device(&json!({ "name": "rio", "answer": "down", "error": "link: connect timed out" }));
    assert_eq!(sim.start_check(MAP).status, 202);
    let done = sim.wait_checked();
    assert_eq!(rows(&done), [row("rio", "failed"), row("spare", "answered")]);
    assert_eq!(
        (&done["passed"], &done["may_save"]),
        (&json!(false), &json!(false)),
        "{done}"
    );
    assert_eq!(
        (&done["devices"][0]["error"], &done["devices"][0]["ms"]),
        (&json!("link: connect timed out"), &Value::Null),
        "{done}"
    );
    let j = sim.put_map(MAP).expect(409);
    assert_eq!(j["error"], "not saved: rio did not answer this node");
    assert_eq!(j["check"]["state"], "done");

    // A check in hand does not change its mind; a new one does.
    let r = sim.ctl("DELETE", "/devices", "");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(sim.put_map(MAP).status, 409);
    sim.save(MAP);
    assert_eq!(sim.map_text(), MAP);
}

/// check.rs:84-86: a device on a subnet this node has no way to is failed
/// with the address it needs. A stand-in's network is the factory record's
/// (flash.rs:340, settings.rs:143-152).
#[test]
fn a_device_off_the_nodes_subnet_fails_the_check_with_the_reason() {
    let map =
        "device near modbus-tcp 192.168.254.60\ndevice far modbus-tcp 10.99.0.7\nin guard bool far di:0\n";
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    assert_eq!(
        sim.get("/api/settings")["net"],
        json!({ "mode": "static", "ip": "192.168.127.250", "prefix": 16, "gateway": "0.0.0.0" })
    );
    assert_eq!(sim.start_check(map).status, 202);
    let done = sim.wait_checked();
    assert_eq!(rows(&done), [row("near", "answered"), row("far", "failed")]);
    let why = off_subnet(&Settings::factory().net, [10, 99, 0, 7]).unwrap();
    assert_eq!(done["devices"][1]["error"], why);
}

/// nodecore check.rs:165-170: a map of sim points has no device to ask and
/// passes. router.rs:498-500: one that is no map is not checked at all.
#[test]
fn a_map_of_sim_points_passes_and_one_that_is_no_map_is_refused() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let bad = sim.start_check(MAP_BAD).expect(422);
    assert!(bad["error"].as_str().unwrap().contains("line 3"), "{bad}");
    assert_eq!(sim.get("/api/io_map/check")["state"], "none");
    sim.save(MAP_SIM);
    assert_eq!(sim.map_text(), MAP_SIM);
    assert_eq!(sim.get("/api/devices"), json!([]));
}

/// The check is RAM (state.rs:172-173): a restart in the middle of one
/// leaves no record, and nothing of it reaches the next boot.
#[test]
fn a_power_cut_during_a_check_leaves_no_record_of_it() {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    sim.device(&json!({ "name": "rio", "answer": "hold" }));
    assert_eq!(sim.start_check(MAP).status, 202);
    assert_eq!(sim.get("/api/io_map/check")["state"], "running");
    sim.power_cycle();
    assert_eq!(sim.get("/api/io_map/check")["state"], "none");
    // The plant is outside the node: the device is still held.
    assert_eq!(sim.start_check(MAP).status, 202);
    assert_eq!(sim.get("/api/io_map/check")["state"], "running");
    sim.device(&json!({ "name": "rio", "answer": "up" }));
    assert_eq!(sim.wait_checked()["may_save"], true);
}

/// io.rs:191-207 and state.rs:366-379: a device whose link is down is
/// `down` with its error, and its points say `stale`, with that error, at
/// their last value; the other points are untouched, and the program runs
/// on. A device no point is on is never spoken to, so its link is never
/// known (io.rs:227-231).
#[test]
fn a_device_that_is_down_makes_its_points_stale_and_the_program_runs_on() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let devices = wait("rio to be up", || {
        let d = sim.get("/api/devices");
        if find(&d, "rio")["state"] == "up" {
            Ok(d)
        } else {
            Err(d.to_string())
        }
    });
    assert_eq!(find(&devices, "rio")["address"], "192.168.254.60:502");
    assert_eq!(find(&devices, "spare")["state"], "unknown", "{devices}");
    let site = sim.get("/api/site");
    assert_eq!(
        site["self"]["status"]["devices"],
        json!({ "up": 1, "down": 0, "unknown": 1 })
    );

    sim.set("go", true);
    sim.wait_signal("lamp", true);
    sim.device(&json!({ "name": "rio", "answer": "down", "error": "link: no reply" }));
    wait("rio's points to be stale", || {
        let l = sim.signal("lamp");
        when(l["quality"] == "stale", l)
    });
    let d = find(&sim.get("/api/devices"), "rio");
    assert_eq!(
        (&d["state"], &d["error"]),
        (&json!("down"), &json!("link: no reply")),
        "{d}"
    );
    let signals = sim.get("/api/signals");
    for name in ["guard", "level", "lamp", "tally"] {
        let s = find(&signals, name);
        assert_eq!(
            (&s["quality"], &s["point_error"]),
            (&json!("stale"), &json!("link: no reply")),
            "{s}"
        );
    }
    assert_eq!(find(&signals, "lamp")["value"], true);
    let go = find(&signals, "go");
    assert_eq!(
        (&go["quality"], &go["point_error"]),
        (&json!("good"), &Value::Null),
        "{go}"
    );
    sim.wait_scans(10);

    // It is the plant that is down: a restart does not mend it. Round 3:
    // the program comes back stopped, and a Run starts it with rio down.
    sim.power_cycle();
    sim.run("press");
    wait("rio to be down after the restart", || {
        let d = find(&sim.get("/api/devices"), "rio");
        when(d["state"] == "down" && d["error"] == "link: no reply", d)
    });
    sim.device(&json!({ "name": "rio", "answer": "up" }));
    wait("rio's points to be good again", || {
        let (d, g) = (find(&sim.get("/api/devices"), "rio"), sim.signal("guard"));
        when(
            d["state"] == "up" && d.get("error").is_none() && g["quality"] == "good",
            (d, g),
        )
    });
}

/// What answers is the plant, so it may change while the node is down. The
/// next boot must come up to the plant as it is then, not as it was, and
/// `DELETE /devices` is a change too.
#[test]
fn a_device_changed_while_the_node_restarts_is_as_changed_after_it() {
    // Round 3: every boot is stopped, and the signals are a running
    // program's, so each boot is followed by a Run.
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(1500).start_running();
    let down = |error: &str| json!({ "name": "rio", "answer": "down", "error": error });
    let is_down = |error: &str| {
        wait("rio to be down, as it was last set", || {
            let (d, g) = (find(&sim.get("/api/devices"), "rio"), sim.signal("guard"));
            when(
                d["state"] == "down" && d["error"] == error && g["point_error"] == error,
                (d, g),
            )
        });
    };
    let is_up = || {
        wait("rio to be up", || {
            let (d, g) = (find(&sim.get("/api/devices"), "rio"), sim.signal("guard"));
            when(d["state"] == "up" && g["quality"] == "good", (d, g))
        });
    };
    is_up();
    sim.cut_power();
    sim.device(&down("link: first"));
    sim.device(&down("link: second"));
    sim.wait_boot(2);
    sim.run("press");
    is_down("link: second");

    sim.cut_power();
    sim.device(&json!({ "name": "rio", "answer": "up" }));
    sim.wait_boot(3);
    sim.run("press");
    is_up();

    sim.device(&down("link: third"));
    is_down("link: third");
    sim.cut_power();
    let r = sim.ctl("DELETE", "/devices", "");
    assert_eq!(r.status, 200, "{}", r.text());
    sim.wait_boot(4);
    sim.run("press");
    is_up();
}

/// The same with the change made at any moment of a short restart, the one
/// at which the new boot takes over among them: the last one set stands.
#[test]
fn a_device_changed_as_a_boot_takes_over_is_not_lost() {
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(20).start();
    for round in 0..12_u64 {
        let n = sim.boots();
        sim.cut_power();
        let mut last = String::new();
        // Until the new boot answers, and once more.
        loop {
            let up = sim.boots() > n;
            last = format!("link: {round} after {}", last.len());
            sim.device(&json!({ "name": "rio", "answer": "down", "error": last }));
            if up {
                break;
            }
            sim.device(&json!({ "name": "rio", "answer": "up" }));
        }
        wait("the last change to stand", || {
            let d = sim
                .attempt("GET", "/api/devices", None, None, "")
                .ok_or("no reply from the API")?;
            let d = find(&d.json(), "rio");
            when(d["state"] == "down" && d["error"] == last.as_str(), d)
        });
        // Changed once only, at the moment the next boot may be taking over.
        sim.cut_power();
        std::thread::sleep(std::time::Duration::from_millis(16 + round % 8));
        sim.device(&json!({ "name": "rio", "answer": "up" }));
        sim.wait_boot(n + 2);
        wait("the one change to stand", || {
            let d = find(&sim.get("/api/devices"), "rio");
            when(d["state"] == "up", d)
        });
    }
}

/// Every internet socket the process has, as `lsof` or `/proc` shows it:
/// the two listeners and their connections, all on loopback.
fn foreign_sockets(pid: u32) -> Vec<String> {
    sockets(pid).into_iter().filter(|s| !on_loopback(s)).collect()
}

#[cfg(target_os = "macos")]
fn sockets(pid: u32) -> Vec<String> {
    let out = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-i", "-p", &pid.to_string(), "-Fn"])
        .output()
        .expect("lsof runs");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix('n').map(str::to_string))
        .collect()
}

/// `a:p` or `a:p->b:q`, both ends in 127.0.0.0/8.
#[cfg(target_os = "macos")]
fn on_loopback(socket: &str) -> bool {
    socket.split("->").all(|end| end.starts_with("127."))
}

#[cfg(target_os = "linux")]
fn sockets(pid: u32) -> Vec<String> {
    let inodes: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .expect("the process's files")
        .filter_map(|f| std::fs::read_link(f.ok()?.path()).ok())
        .filter_map(|l| {
            let l = l.to_string_lossy().into_owned();
            Some(l.strip_prefix("socket:[")?.strip_suffix(']')?.to_string())
        })
        .collect();
    ["tcp", "tcp6", "udp", "udp6", "raw", "raw6"]
        .iter()
        .filter_map(|t| std::fs::read_to_string(format!("/proc/{pid}/net/{t}")).ok())
        .flat_map(|t| t.lines().skip(1).map(str::to_string).collect::<Vec<_>>())
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let inode = f.get(9)?;
            inodes
                .iter()
                .any(|i| i == inode)
                .then(|| format!("{}->{}", f[1], f[2]))
        })
        .collect()
}

/// The kernel's hex, little-endian: 127.0.0.1 ends in `7F`. A listener's
/// far end is all zeros.
#[cfg(target_os = "linux")]
fn on_loopback(socket: &str) -> bool {
    let (near, far) = socket.split_once("->").unwrap();
    let ip = |end: &str| end.split(':').next().unwrap_or("").to_string();
    let (near, far) = (ip(near), ip(far));
    near.len() == 8 && near.ends_with("7F") && (far == "00000000" || far.ends_with("7F"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn sockets(_pid: u32) -> Vec<String> {
    Vec::new()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn on_loopback(_socket: &str) -> bool {
    true
}

#[track_caller]
fn nothing_outside(sim: &Sim, when: &str) {
    for _ in 0..10 {
        let out = foreign_sockets(sim.pid());
        assert!(out.is_empty(), "{when}: {out:?}");
    }
}

/// A node dials the devices of its map all the time, and those of a map it
/// is asked to check. A stand-in must dial none: the addresses in a
/// customer's map may be a live machine's. A listener stands in for one
/// device and must never be called; the process's own sockets are read
/// while the links are up and while a check is in the middle of a device.
/// Nor does it serve the shares (`share_server.rs`: port 502) or announce
/// itself (`beacon.rs`). What this cannot see is a datagram sent and its
/// socket closed between two looks.
#[test]
fn it_contacts_no_device_and_opens_no_port_but_its_two() {
    let device = TcpListener::bind("127.0.0.1:0").unwrap();
    device.set_nonblocking(true).unwrap();
    let here = device.local_addr().unwrap();
    let map = format!(
        "device bait modbus-tcp {here}\n\
         device rio modbus-tcp 192.168.254.60\n\
         device drive enip-io 192.168.254.61 config=1 o2t=112:36 t2o=100:16\n\
         device far modbus-tcp 203.0.113.9\n\
         in a bool bait di:0\nout b bool bait coil:0\n\
         in c bool rio di:0\nin d int drive in:4:i32\nout e int drive out:0:u32\n\
         in f bool far di:0\n\
         share passes int hr:0:i32\n"
    );
    let sim = Start::with(&map, ("press", PRESS)).start_running();
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert!(
            sockets(sim.pid()).len() >= 2,
            "its two listeners are seen: {:?}",
            sockets(sim.pid())
        );
    }
    wait("the links to be up", || {
        let d = sim.get("/api/devices");
        when(
            ["bait", "rio", "drive"]
                .iter()
                .all(|n| find(&d, n)["state"] == "up"),
            d,
        )
    });
    sim.wait_scans(50);
    nothing_outside(&sim, "running");

    sim.device(&json!({ "name": "drive", "answer": "hold" }));
    assert_eq!(sim.start_check(&map).status, 202);
    wait("the check to reach drive", || {
        let c = sim.get("/api/io_map/check");
        when(rows(&c)[1] == row("rio", "answered"), c)
    });
    nothing_outside(&sim, "checking");
    sim.device(&json!({ "name": "drive", "answer": "up" }));
    sim.wait_checked();
    nothing_outside(&sim, "checked");
    sim.power_cycle();
    nothing_outside(&sim, "after a restart");

    let called = device.accept();
    assert!(
        called
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
        "the device at {here} was called: {called:?}"
    );
}
