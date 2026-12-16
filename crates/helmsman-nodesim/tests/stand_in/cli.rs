//! The command line, the ready line and the end of the process.

use crate::fixtures::{MAP, PRESS};
use crate::harness::{Scratch, Start, TOKEN, run_to_end};

/// Runs with `args`, which it must refuse: a non-zero exit, nothing on
/// stdout (a script would read a ready line there), and what it said.
#[track_caller]
fn refused(args: &[&str]) -> String {
    let (status, out, err) = run_to_end(args);
    assert!(!status.success(), "{args:?} was taken; stderr: {err}");
    assert_eq!(out, "", "{args:?} printed a ready line");
    err
}

/// It runs programs and takes deploys, and its control port has no token:
/// neither may be reached from another machine.
#[test]
fn an_address_off_loopback_is_refused_on_either_port() {
    for bad in [
        "0.0.0.0:0",
        "192.168.254.1:0",
        "10.0.0.1:8080",
        "[::]:0",
        "128.0.0.1:0",
    ] {
        for (flag, args) in [
            ("--listen", ["--listen", bad, "--control", "127.0.0.1:0"]),
            ("--control", ["--listen", "127.0.0.1:0", "--control", bad]),
        ] {
            let err = refused(&args);
            assert!(
                err.contains("loopback") && err.contains(flag),
                "{args:?} does not say which flag and why: {err}"
            );
        }
    }
}

#[test]
fn a_flag_it_does_not_know_or_cannot_read_is_refused_by_name() {
    let ports = ["--listen", "127.0.0.1:0", "--control", "127.0.0.1:0"];
    for (named, extra) in [
        ("--wat", vec!["--wat", "1"]),
        ("--wat", vec!["--wat"]),
        ("--token", vec!["--token"]),
        ("--reboot-ms", vec!["--reboot-ms", "soon"]),
        ("--reboot-ms", vec!["--reboot-ms", "-1"]),
        ("--program", vec!["--program", "press"]),
        ("--program", vec!["--program", "=x.st"]),
    ] {
        let args: Vec<&str> = ports.iter().copied().chain(extra).collect();
        let err = refused(&args);
        assert!(err.contains(named), "{args:?} does not name {named}: {err}");
    }
    for flag in ["--listen", "--control"] {
        let err = refused(&[flag, "not-an-address"]);
        assert!(err.contains(flag), "{flag}: {err}");
    }
}

/// A value on the command line may be the token, with its flag mistyped:
/// nothing after an unknown flag, or after its `=`, and no stray argument
/// is ever repeated. The flag's own name is, so the mistake can be found.
#[test]
fn a_mistyped_token_flag_or_a_stray_argument_never_prints_its_value() {
    let ports = ["--listen", "127.0.0.1:0", "--control", "127.0.0.1:0"];
    for (named, extra) in [
        ("--tokn", vec!["--tokn=qz7secret"]),
        ("--tokn", vec!["--tokn", "qz7secret"]),
        ("--TOKEN", vec!["--TOKEN=qz7secret"]),
        ("--token", vec!["--token=qz7secret"]),
        ("-token", vec!["-token", "qz7secret"]),
        ("--tokn", vec!["--tokn==qz7secret=qz7secret"]),
        ("argument", vec!["qz7secret"]),
        ("argument", vec!["token=qz7secret"]),
        ("argument", vec!["--token", "tok", "qz7secret"]),
    ] {
        let after: Vec<&str> = ports.iter().copied().chain(extra.clone()).collect();
        let before: Vec<&str> = extra.into_iter().chain(ports).collect();
        for args in [after, before] {
            let err = refused(&args);
            assert!(!err.contains("qz7secret"), "{args:?} repeats the value: {err}");
            assert!(err.contains(named), "{args:?} does not say {named}: {err}");
        }
    }
}

/// A file that is not there is a mistyped command, not something a node
/// could have on its flash.
#[test]
fn a_file_that_cannot_be_read_is_refused_by_name() {
    let files = Scratch::new();
    let gone = files.path("gone.txt");
    let gone = gone.to_str().unwrap();
    let program = format!("press={gone}");
    for extra in [["--io-map", gone], ["--program", &program]] {
        let args: Vec<&str> = ["--listen", "127.0.0.1:0", "--control", "127.0.0.1:0"]
            .into_iter()
            .chain(extra)
            .collect();
        let err = refused(&args);
        assert!(err.contains("gone.txt"), "{args:?}: {err}");
    }
}

/// A token the settings record cannot hold (nodecore settings.rs:160-191:
/// at most 64 bytes, printable ASCII) could never be on a node. It is
/// refused without being repeated.
#[test]
fn a_token_no_node_could_hold_is_refused_and_not_repeated() {
    let long = "q".repeat(65);
    for bad in [long.as_str(), "qqq qqq", "qqq\nqqq", "qqq\u{e9}"] {
        let err = refused(&[
            "--listen",
            "127.0.0.1:0",
            "--control",
            "127.0.0.1:0",
            "--token",
            bad,
        ]);
        assert!(err.contains("--token"), "{err}");
        assert!(!err.contains("qqq"), "the token is in the message: {err}");
    }
}

#[test]
fn the_ready_line_names_two_loopback_ports_that_answer() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for a in [sim.api, sim.control] {
        assert!(a.ip().is_loopback() && a.port() != 0, "{a}");
    }
    assert_ne!(sim.api, sim.control);
    assert_eq!(sim.get("/api/node")["program_bytes"], PRESS.len());
    assert_eq!(sim.boots(), 1, "the first boot is boot 1");
}

/// A test that is killed must not leave a stand-in behind (CLAUDE.md,
/// "Test helpers that start the binary").
#[test]
fn it_ends_when_its_stdin_closes_even_mid_reboot_or_with_streams_open() {
    let mut sim = Start::with(MAP, ("press", PRESS)).start();
    let mut open = sim.events();
    open.next();
    sim.close_stdin();
    open.wait_end();

    let mut sim = Start::with(MAP, ("press", PRESS)).reboot_ms(600_000).start();
    sim.cut_power();
    sim.close_stdin();
}

/// Whatever is asked of it, nothing it prints has the token in it.
#[test]
fn nothing_it_prints_has_the_token() {
    let mut sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.deploy("press", "not a program").status, 422);
    assert_eq!(sim.control("press", "stop").status, 200);
    sim.power_cycle();
    sim.close_stdin();
    let said = sim.said();
    assert!(said.contains("\"api\""), "the ready line was captured: {said}");
    assert!(!said.contains(TOKEN), "{said}");
}
