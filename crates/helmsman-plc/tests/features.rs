//! docs/FEATURES.md held to the box: every route the box lists at
//! `GET /api` and every agent profile its `--help` asks the relay for is
//! under a feature with a journey, and the manifest names no route or
//! profile the box no longer has (docs/PARITY.md). The tabs are
//! helmsman-canvas `features_tests.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use helmsman_compat::boxp::{self, BoxProc};
use helmsman_compat::client;
use helmsman_compat::features::{self, Manifest, Surface};
use helmsman_compat::relay;

const FILE: &str = "docs/FEATURES.md";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn manifest() -> Manifest {
    let text = std::fs::read_to_string(root().join(FILE)).unwrap();
    Manifest::parse(&text).unwrap_or_else(|e| panic!("{FILE} does not read:\n{}", e.join("\n")))
}

/// A work directory no other copy of this suite shares.
fn work(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("features-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn every_route_the_box_lists_is_under_a_feature() {
    let bin = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let b = BoxProc::start(bin, &root(), &work("routes"), &[]).unwrap();
    let (status, index) = client::get(&b.url, "/api", None).unwrap();
    assert_eq!(status, 200, "GET /api: {index}\n{}", b.log_tail());
    let have: BTreeSet<Surface> = index["endpoints"]
        .as_array()
        .unwrap_or_else(|| panic!("no endpoints in {index}"))
        .iter()
        .map(|e| {
            let s = format!(
                "{} {}",
                e["method"].as_str().unwrap(),
                e["path"].as_str().unwrap()
            );
            Surface::parse(&s)
                .unwrap_or_else(|err| panic!("the box lists a route the manifest cannot write: {err}"))
        })
        .collect();
    assert!(
        have.len() > 50,
        "the box lists only {} routes: {index}",
        have.len()
    );
    let (missing, stale) = manifest().coverage(&have, |s| matches!(s, Surface::Route { .. }));
    assert!(
        missing.is_empty() && stale.is_empty(),
        "{}",
        features::explain(FILE, &missing, &stale)
    );
}

#[test]
fn every_agent_profile_the_box_asks_for_is_under_a_feature() {
    let bin = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let help = boxp::help_text(bin).unwrap();
    let have: BTreeSet<Surface> = relay::default_agents(&help)
        .iter()
        .map(|(flag, _)| Surface::profile_of_flag(flag).unwrap_or_else(|| panic!("{flag} names no role")))
        .collect();
    assert!(
        have.contains(&Surface::Profile("chat".into())),
        "no --relay-agent in --help:\n{help}"
    );
    let (missing, stale) = manifest().coverage(&have, |s| matches!(s, Surface::Profile(_)));
    assert!(
        missing.is_empty() && stale.is_empty(),
        "{}",
        features::explain(FILE, &missing, &stale)
    );
}

#[test]
fn a_route_the_manifest_lacks_is_named_with_what_to_do() {
    // The message a contributor sees, so it has to say which file and what to add.
    let have: BTreeSet<Surface> = [Surface::parse("POST /api/new-thing").unwrap()].into();
    let (missing, stale) = manifest().coverage(&have, |s| matches!(s, Surface::Route { .. }));
    assert_eq!(missing, vec![Surface::parse("POST /api/new-thing").unwrap()]);
    assert!(
        stale.len() > 50,
        "every real route reads as stale against a box with one"
    );
    let m = features::explain(FILE, &missing, &stale[..1]);
    assert!(
        m.contains("docs/FEATURES.md has no feature for these") && m.contains("`POST /api/new-thing`"),
        "{m}"
    );
    assert!(m.contains("no longer has them"), "{m}");
}

/// The parity run (helmsman-compat `parity`, docs/PARITY.md) on this
/// checkout's own box: every journey written so far passes, so a dev
/// change that breaks a feature's main path fails here before it can
/// show up as a gap between dev and live.
#[test]
fn every_written_journey_passes_on_this_box() {
    use helmsman_compat::parity::{self, Outcome};
    let bin = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let outcomes = parity::check(bin, &root().join(FILE), &work("journeys"), &[]).unwrap();
    let failed: Vec<String> = outcomes
        .iter()
        .filter_map(|(id, o)| match o {
            Outcome::Fail(d) => Some(format!("{id}: {d}")),
            _ => None,
        })
        .collect();
    assert!(
        failed.is_empty(),
        "journeys that failed:\n{}",
        failed.join("\n\n")
    );
    let passed = outcomes
        .iter()
        .filter(|(_, o)| matches!(o, Outcome::Pass(_)))
        .count();
    assert!(passed >= 6, "only {passed} journeys passed: {outcomes:?}");
    // Device settings is walked in this same run, against the console
    // simulator the run starts on a port the OS gave and hands the box by
    // its start option (card `parity-device-config`): it passes, and its
    // pass says it read the settings, set MOD_LOC, took a snapshot and found
    // no drift. It is neither pending nor skipped.
    let config = outcomes
        .iter()
        .find(|(id, _)| id == "device-config")
        .map(|(_, o)| o);
    match config {
        Some(Outcome::Pass(seen)) => {
            let seen = seen.to_ascii_lowercase();
            for step in ["mod_loc", "snapshot", "drift"] {
                assert!(
                    seen.contains(step),
                    "device-config passed without saying `{step}`: {seen}"
                );
            }
        }
        other => panic!("device-config must pass on the console simulator in this run: {other:?}"),
    }
    // No relay stands behind this box: the agent journeys are not run,
    // which is neither a pass nor a failure.
    for id in AGENT {
        let o = outcomes.iter().find(|(j, _)| j == id).map(|(_, o)| o);
        assert!(
            matches!(o, Some(Outcome::NotRun(why)) if why.contains("needs a relay")),
            "{id} without a relay: {o:?}"
        );
    }
}

/// A manifest of one row, Device settings, copied from docs/FEATURES.md, so
/// a run walks only `device-config` and starts nothing else.
fn device_config_manifest(dir: &Path) -> PathBuf {
    let text = std::fs::read_to_string(root().join(FILE)).unwrap();
    let row = text
        .lines()
        .find(|l| l.starts_with('|') && l.contains("`device-config`"))
        .expect("docs/FEATURES.md has the device-config row");
    let path = dir.join("one-row.md");
    std::fs::write(
        &path,
        format!("| Feature | Journey | Surfaces |\n|---|---|---|\n{row}\n"),
    )
    .unwrap();
    path
}

/// Every file called `name` under `dir`.
fn files_named(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            files_named(&p, name, out);
        } else if p.file_name().is_some_and(|n| n == name) {
            out.push(p);
        }
    }
}

/// The `device-config` journey touches only what it started: the map it
/// deploys names the simulator's own ports and none of the protocol ports a
/// real unit (or anything else on this machine) could be listening on, 502
/// (Modbus TCP) and 44818 (EtherNet/IP). Read from the project the journey
/// left in the box's state directory; nothing here binds those ports.
#[test]
fn the_device_config_journey_names_no_default_protocol_port() {
    use helmsman_compat::parity::{self, Outcome};
    let bin = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let dir = work("journey-map");
    let manifest = device_config_manifest(&dir);
    let run = dir.join("run");
    let outcomes = parity::check(bin, &manifest, &run, &[]).unwrap();
    assert!(
        matches!(outcomes.as_slice(), [(id, Outcome::Pass(_))] if id == "device-config"),
        "the one-row run passes: {outcomes:?}"
    );
    let mut maps = Vec::new();
    files_named(&run, "io.map", &mut maps);
    let mut lines = Vec::new();
    for m in &maps {
        for l in std::fs::read_to_string(m).unwrap().lines() {
            if l.trim_start().starts_with("device ") {
                lines.push(l.to_string());
            }
        }
    }
    assert!(!lines.is_empty(), "the journey deployed a device line: {maps:?}");
    for l in &lines {
        let words: Vec<&str> = l.split_whitespace().collect();
        // `device ID DRIVER ENDPOINT ...`: the endpoint carries a port.
        let endpoint = words.get(3).copied().unwrap_or_default();
        let endpoint_port = endpoint.rsplit_once(':').map(|(_, p)| p);
        assert!(
            endpoint_port.is_some_and(|p| p.parse::<u16>().is_ok()),
            "the device line must name an explicit port in its endpoint ({endpoint}): {l}"
        );
        // Every transport of the profile has an explicit port key.
        let profile = std::fs::read_to_string(root().join("docs/devices/moxa-iologik-e1213.device")).unwrap();
        let transports: Vec<&str> = profile
            .lines()
            .filter_map(|t| t.strip_prefix("transport "))
            .filter_map(|t| t.split_whitespace().next())
            .collect();
        assert!(!transports.is_empty(), "the profile names transports");
        for t in transports {
            // A transport the line does not mention uses its default port.
            let key = format!("{t}.port=");
            let given = words.iter().find_map(|w| w.strip_prefix(key.as_str()));
            assert!(
                given.is_some_and(|p| p.parse::<u16>().is_ok()),
                "the device line must give an explicit `{key}N` for the profile's transport {t}: {l}"
            );
        }
        // And none of the explicit ports is a default.
        for w in &words {
            let port = if let Some((_, p)) = w.split_once("port=") {
                Some(p)
            } else if *w == endpoint {
                endpoint_port
            } else {
                None
            };
            if let Some(p) = port {
                assert!(
                    p != "502" && p != "44818",
                    "the journey's device line names a default protocol port ({w}): {l}"
                );
            }
        }
    }
}

/// A box older than the start option (the live one before it ships): its
/// `--help` does not list `--devconf-console-port` and it refuses the
/// option as an unknown flag. The parity run walks it, and Device settings
/// comes back as not run on it, with the reason: neither a failure nor a
/// pass, so `make ship` reads a gap and never a regression (docs/PARITY.md).
#[cfg(unix)]
#[test]
fn a_box_without_the_console_option_reports_device_config_as_not_run() {
    use helmsman_compat::parity::{self, Outcome};
    use std::os::unix::fs::PermissionsExt as _;
    let real = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let dir = work("old-box");
    let old = dir.join("old-helmsman-plc");
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = --devconf-console-port ]; then echo \"unknown flag $a\" >&2; exit 2; fi\ndone\nif [ \"$1\" = --help ]; then \"{real}\" --help 2>&1 | grep -v devconf-console-port; exit 0; fi\nexec \"{real}\" \"$@\"\n",
        real = real.display()
    );
    // The executable is made by a `cp` child, never by this process. A file
    // this process holds open for writing can be inherited by a child that
    // another test thread forks in that moment, and exec of the file then
    // fails with "Text file busy" until that child has exec'd. The source
    // is only ever read, so its descriptor leaking is harmless.
    let src = dir.join("old-helmsman-plc.src");
    std::fs::write(&src, script).unwrap();
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cp = std::process::Command::new("cp")
        .arg(&src)
        .arg(&old)
        .status()
        .unwrap();
    assert!(cp.success(), "cp of the stand-in failed: {cp}");
    let help = boxp::help_text(&old).unwrap();
    assert!(
        !help.contains("devconf-console-port"),
        "the stand-in is an old box:\n{help}"
    );

    let manifest = device_config_manifest(&dir);
    let outcomes = parity::check(&old, &manifest, &dir.join("run"), &[]).unwrap();
    let o = outcomes
        .iter()
        .find(|(id, _)| id == "device-config")
        .map(|(_, o)| o);
    match o {
        Some(Outcome::NotRun(why)) => assert!(
            why.contains("--devconf-console-port"),
            "the reason names the option the box lacks: {why}"
        ),
        other => panic!("device-config on a box without the option must be NotRun, not {other:?}"),
    }
    let (found, _) = parity::findings(&outcomes);
    assert!(
        found.iter().all(|f| !f.check.contains("device-config")),
        "device-config is no finding on an old box (not a pass, not a failure): {found:?}"
    );
    // Only the one journey was walked: no other journey ran again.
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    let failed: Vec<_> = outcomes
        .iter()
        .filter(|(_, o)| matches!(o, Outcome::Fail(_)))
        .collect();
    assert!(failed.is_empty(), "no journey fails on an old box: {failed:?}");
}

const AGENT: [&str; 5] = ["explain", "requirements", "chat", "design", "help"];

/// `agent-relay-local`, only as `COMPAT_RELAY_BIN` names it. Never a
/// build found on disk: one left beside the checkout from an older
/// agent-relay (the Studio's was from 2026-11-15) serves no design or help
/// profile, and the test's verdict would depend on whatever build was
/// lying there. `make ship` and `make compat` pass the relay they build.
fn relay_bin() -> Option<PathBuf> {
    std::env::var_os("COMPAT_RELAY_BIN").map(PathBuf::from)
}

/// The agent journeys (explain, requirements, chat, design, help) on this
/// checkout's box with a candidate relay in front of the stub model. It
/// does not run, and says so, when there is no relay program to find:
/// build one (`cargo build -p agent-relay-local` in agent-relay at dev)
/// and give it as `COMPAT_RELAY_BIN`; `HELMSMAN_REQUIRE_RELAY=1` turns
/// "not found" into a failure.
#[test]
fn every_agent_journey_passes_on_this_box_behind_the_stub() {
    use helmsman_compat::parity::{self, AgentSide, Outcome};
    let Some(relay_bin) = relay_bin() else {
        assert!(
            std::env::var_os("HELMSMAN_REQUIRE_RELAY").is_none(),
            "no agent-relay-local to run the agent journeys against (COMPAT_RELAY_BIN)"
        );
        eprintln!(
            "NOT RUN: the agent journeys need agent-relay-local built at agent-relay's dev; name it with COMPAT_RELAY_BIN"
        );
        return;
    };
    let bin = Path::new(env!("CARGO_BIN_EXE_helmsman-plc"));
    let outcomes = parity::check_with(
        bin,
        &root().join(FILE),
        &work("agent"),
        &[],
        &AgentSide::Stub { relay_bin },
    )
    .unwrap();
    let report: Vec<String> = AGENT
        .iter()
        .map(|id| {
            let o = outcomes.iter().find(|(j, _)| j == id).map(|(_, o)| o);
            match o {
                Some(Outcome::Pass(_)) => format!("{id}: ok"),
                other => format!("{id}: {other:?}"),
            }
        })
        .collect();
    assert!(
        report.iter().all(|r| r.ends_with(": ok")),
        "agent journeys on the stub:\n{}",
        report.join("\n\n")
    );
}
