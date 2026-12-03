//! scripts/install.sh and scripts/package-release.sh: what a user runs to
//! put a release on a Linux machine or a Mac. Run in a temp root
//! (`HELMSMAN_INSTALL_ROOT`: every path below it, systemd left alone) on
//! archives made here. The contract: what a release holds is installed
//! where the unit looks for it (on a Mac: the binary and the editor, no
//! service); an install that is already there keeps its settings; and an
//! archive that is not exactly a release for this system (a wrong
//! checksum, a path that leaves the folder, a link, a stray file, a
//! missing piece, the other system's release) installs nothing at all.
//!
//! The suite runs on Linux and macOS hosts alike, so every test names the
//! system it means (`HELMSMAN_INSTALL_SYSTEM`) and the machine
//! (`HELMSMAN_INSTALL_MACHINE`); only
//! `without_an_override_the_installer_takes_the_hosts_system` reads the host.

// Bash scripts for a Linux machine or a Mac: Unix hosts only.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const TARGET: &str = "x86_64-unknown-linux-musl";
/// The Mac release: Apple Silicon only.
const MAC: &str = "aarch64-apple-darwin";

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A fresh folder under the test's temp dir.
fn fresh(what: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "install-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(cmd: &mut Command) -> Output {
    // Whatever locale the caller has, the scripts' patterns are bytes.
    cmd.env("LC_ALL", "C").output().expect("bash runs")
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A stand-in box (a script that says `text`) and an editor of two files.
fn pieces(dir: &Path, text: &str) -> (PathBuf, PathBuf) {
    let bin = dir.join("helmsman-plc");
    fs::write(&bin, format!("#!/bin/sh\necho {text}\n")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let ui = dir.join("canvas-dist");
    fs::create_dir_all(ui.join("assets")).unwrap();
    fs::write(
        ui.join("index.html"),
        format!("<!doctype html><title>{text}</title>"),
    )
    .unwrap();
    fs::write(ui.join("assets/app.wasm"), text).unwrap();
    (bin, ui)
}

/// A release archive as scripts/package-release.sh packs it.
fn packed(text: &str) -> PathBuf {
    packed_for(TARGET, text)
}

/// `target`'s release archive as scripts/package-release.sh packs it.
fn packed_for(target: &str, text: &str) -> PathBuf {
    let dir = fresh("pack");
    let (bin, ui) = pieces(&dir, text);
    let out = run(Command::new("bash")
        .arg(repo().join("scripts/package-release.sh"))
        .args([
            target.as_ref(),
            bin.as_os_str(),
            ui.as_os_str(),
            dir.join("dist").as_os_str(),
        ]));
    assert!(out.status.success(), "{target}: {}", said(&out));
    dir.join("dist").join(format!("helmsman-{target}.tar.gz"))
}

/// The members of an archive, directories without their slash, sorted.
fn members(archive: &Path) -> Vec<String> {
    let listed = run(Command::new("tar").arg("-tzf").arg(archive));
    assert!(listed.status.success(), "{}", said(&listed));
    let mut names: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(|l| l.trim_end_matches('/').to_string())
        .collect();
    names.sort();
    names
}

/// `d` laid out as a release is before it is packed: the stand-in box,
/// a unit, and the editor under `ui/`.
fn staged(d: &Path) {
    pieces(d, "x");
    fs::rename(d.join("canvas-dist"), d.join("ui")).unwrap();
    fs::write(d.join("helmsman-plc.service"), "[Unit]\n").unwrap();
}

/// `d` laid out as a Mac release is before it is packed: the stand-in box
/// and the editor under `ui/`, no unit.
fn staged_mac(d: &Path) {
    pieces(d, "x");
    fs::rename(d.join("canvas-dist"), d.join("ui")).unwrap();
}

/// An archive of `stage`'s `members`, with its checksum, named as a release.
fn archive_of(stage: &Path, members: &[&str]) -> PathBuf {
    archive_named(stage, TARGET, members)
}

/// An archive of `stage`'s `members`, with its checksum, named as
/// `target`'s release.
fn archive_named(stage: &Path, target: &str, members: &[&str]) -> PathBuf {
    let name = format!("helmsman-{target}.tar.gz");
    let out = stage.join(&name);
    let tar = run(Command::new("tar")
        .current_dir(stage)
        .arg("-czf")
        .arg(&out)
        .args(members));
    assert!(tar.status.success(), "{}", said(&tar));
    with_checksum(stage, &name);
    out
}

/// `stage/name`'s `.sha256` beside it, as a release carries it.
fn with_checksum(stage: &Path, name: &str) {
    let sum = run(Command::new("bash").current_dir(stage).arg("-c").arg(format!(
        "if command -v sha256sum >/dev/null; then sha256sum {name}; else shasum -a 256 {name}; fi > {name}.sha256"
    )));
    assert!(sum.status.success(), "{}", said(&sum));
}

/// A member of a hand-written archive: its name exactly as stored, its
/// bytes (`None`: a directory) and its mode.
type Member<'a> = (&'a str, Option<&'a [u8]>, u32);

/// `target`'s release archive in `stage`, with its checksum, written byte
/// by byte (ustar, then gzip) so every member's name is stored exactly as
/// given: GNU tar drops a leading `../` when it packs and bsdtar keeps it,
/// so an archive the host's tar packs would not hold the same names on a
/// Linux runner as on a Mac.
fn written_archive(stage: &Path, target: &str, entries: &[Member]) -> PathBuf {
    fn octal(field: &mut [u8], value: u64) {
        let digits = format!("{value:0width$o}", width = field.len() - 1);
        field[..digits.len()].copy_from_slice(digits.as_bytes());
    }
    let mut tar = Vec::new();
    for &(name, bytes, mode) in entries {
        assert!(name.len() < 100, "{name}: a ustar name has 100 bytes");
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        octal(&mut header[100..108], u64::from(mode));
        octal(&mut header[108..116], 0);
        octal(&mut header[116..124], 0);
        octal(&mut header[124..136], bytes.map_or(0, |b| b.len() as u64));
        octal(&mut header[136..148], 0);
        header[148..156].fill(b' ');
        header[156] = if bytes.is_some() { b'0' } else { b'5' };
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        octal(&mut header[148..155], sum);
        tar.extend_from_slice(&header);
        if let Some(b) = bytes {
            tar.extend_from_slice(b);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
    }
    tar.resize(tar.len() + 1024, 0);
    let name = format!("helmsman-{target}.tar.gz");
    let plain = stage.join(format!("helmsman-{target}.tar"));
    fs::write(&plain, tar).unwrap();
    let gz = Command::new("gzip").arg("-nc").arg(&plain).output().unwrap();
    assert!(gz.status.success(), "{}", said(&gz));
    fs::remove_file(&plain).unwrap();
    let out = stage.join(&name);
    fs::write(&out, gz.stdout).unwrap();
    with_checksum(stage, &name);
    out
}

/// A release for `target` as [`written_archive`] writes it (the unit only
/// for Linux), and `extra` beside its members.
fn written_release_with(stage: &Path, target: &str, extra: &str) -> PathBuf {
    let mut entries: Vec<Member> = vec![
        ("helmsman-plc", Some(b"#!/bin/sh\necho x\n"), 0o755),
        ("ui/", None, 0o755),
        ("ui/index.html", Some(b"<!doctype html><title>x</title>"), 0o644),
        (extra, Some(b"x"), 0o644),
    ];
    if target != MAC {
        entries.insert(1, ("helmsman-plc.service", Some(b"[Unit]\n"), 0o644));
    }
    written_archive(stage, target, &entries)
}

/// The installer on an `x86_64` Linux machine, whatever the host is.
fn install(root: &Path, args: &[&str]) -> Output {
    run(installer(root, "Linux", "x86_64").args(args))
}

/// The installer on `system` (`uname -s`) and `machine` (`uname -m`),
/// into `root`. Nothing it runs leaves the machine: a download goes to a
/// proxy on port 1, which nothing listens on, so a tag that should have
/// been refused fails here (and says "fetching") instead of reaching out.
fn installer(root: &Path, system: &str, machine: &str) -> Command {
    let mut cmd = Command::new("bash");
    cmd.arg(repo().join("scripts/install.sh"))
        .env("HELMSMAN_INSTALL_ROOT", root)
        .env("HELMSMAN_INSTALL_SYSTEM", system)
        .env("HELMSMAN_INSTALL_MACHINE", machine)
        .env("https_proxy", "http://127.0.0.1:1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("all_proxy", "http://127.0.0.1:1")
        .env_remove("no_proxy")
        .env_remove("NO_PROXY");
    cmd
}

/// The installer on an Apple Silicon Mac.
fn install_mac(root: &Path, args: &[&str]) -> Output {
    run(installer(root, "Darwin", "arm64").args(args))
}

/// Every file under `root`, relative, sorted.
fn tree(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && !p.is_symlink() {
                walk(&p, root, out);
            } else {
                out.push(p.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[test]
fn a_release_is_installed_where_the_unit_looks_and_the_installed_box_runs() {
    let root = fresh("root");
    let archive = packed("first");
    // Exactly a release's members, whatever machine packed it: a Mac's tar
    // adds a `._name` beside a file with extended attributes, and the
    // installer refuses such an archive (found on 2026-11-23).
    let listed = run(Command::new("tar").arg("-tzf").arg(&archive));
    let mut names: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(|l| l.trim_end_matches('/').to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "helmsman-plc",
            "helmsman-plc.service",
            "ui",
            "ui/assets",
            "ui/assets/app.wasm",
            "ui/index.html"
        ]
    );
    let out = install(&root, &["--local", archive.to_str().unwrap()]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("verifying sha256"), "{}", said(&out));
    assert_eq!(
        tree(&root),
        [
            "etc/helmsman-plc/env",
            "etc/helmsman-plc/relay-token",
            "etc/systemd/system/helmsman-plc.service",
            "usr/local/bin/helmsman-plc",
            "usr/local/share/helmsman-plc/ui/assets/app.wasm",
            "usr/local/share/helmsman-plc/ui/index.html",
        ]
    );
    // The unit that ships is the repository's, and what it reads is there:
    // its EnvironmentFile with every variable it expands, and the file it
    // loads as the relay token's credential.
    let unit = fs::read_to_string(root.join("etc/systemd/system/helmsman-plc.service")).unwrap();
    assert_eq!(
        unit,
        fs::read_to_string(repo().join("deploy/helmsman-plc.service")).unwrap()
    );
    let env = fs::read_to_string(root.join("etc/helmsman-plc/env")).unwrap();
    assert_eq!(
        env,
        "PLC_SOURCE=--projects\nPLC_SEED=\nPLC_SCAN_MS=10\nPLC_API=127.0.0.1:8080\nPLC_UI=/usr/local/share/helmsman-plc/ui\nPLC_RELAY_ARGS=\n",
        "closed to the network unless asked, and the unit's real paths"
    );
    for var in [
        "PLC_SOURCE",
        "PLC_SEED",
        "PLC_SCAN_MS",
        "PLC_API",
        "PLC_UI",
        "PLC_RELAY_ARGS",
    ] {
        assert!(unit.contains(var), "the unit reads {var}");
    }
    assert!(unit.contains("LoadCredential=relay-token:/etc/helmsman-plc/relay-token"));
    let token = root.join("etc/helmsman-plc/relay-token");
    assert_eq!(fs::read(&token).unwrap(), b"");
    assert_eq!(fs::metadata(&token).unwrap().permissions().mode() & 0o777, 0o600);
    let bin = root.join("usr/local/bin/helmsman-plc");
    assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
    let ran = run(&mut Command::new(&bin));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "first\n");
}

#[test]
fn an_upgrade_replaces_the_box_and_the_whole_editor_and_keeps_the_settings() {
    let root = fresh("root");
    let first = packed("first");
    assert!(
        install(&root, &["--lan", "--local", first.to_str().unwrap()])
            .status
            .success()
    );
    let env = root.join("etc/helmsman-plc/env");
    assert!(
        fs::read_to_string(&env)
            .unwrap()
            .contains("PLC_API=0.0.0.0:8080\n"),
        "--lan on a first install"
    );
    // The owner's own settings, a paired relay, and a file the old editor
    // had that the new one does not.
    fs::write(
        &env,
        "PLC_SOURCE=--projects\nPLC_API=10.0.0.5:9000\nPLC_RELAY_ARGS=--relay https://r\n",
    )
    .unwrap();
    fs::write(root.join("etc/helmsman-plc/relay-token"), "hmr1_secret").unwrap();
    let stale = root.join("usr/local/share/helmsman-plc/ui/old-0123.wasm");
    fs::write(&stale, "old").unwrap();

    let second = packed("second");
    let out = install(&root, &["--lan", "--local", second.to_str().unwrap()]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(
        fs::read_to_string(&env).unwrap(),
        "PLC_SOURCE=--projects\nPLC_API=10.0.0.5:9000\nPLC_RELAY_ARGS=--relay https://r\n",
        "the settings are the owner's"
    );
    assert_eq!(
        fs::read_to_string(root.join("etc/helmsman-plc/relay-token")).unwrap(),
        "hmr1_secret"
    );
    let ran = run(&mut Command::new(root.join("usr/local/bin/helmsman-plc")));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "second\n");
    assert!(
        fs::read_to_string(root.join("usr/local/share/helmsman-plc/ui/index.html"))
            .unwrap()
            .contains("second")
    );
    assert!(!stale.exists(), "nothing of the old editor is left to be served");
    assert!(
        !tree(&root)
            .iter()
            .any(|f| f.contains(".new") || f.contains(".old"))
    );
}

#[test]
fn an_archive_that_is_not_exactly_a_release_installs_nothing() {
    // (what it is, how it is made, what the installer says)
    type Make = fn(&Path) -> PathBuf;
    let cases: [(&str, Make, &str); 8] = [
        (
            "a checksum that does not match",
            |_| {
                let a = packed("tampered");
                let mut bytes = fs::read(&a).unwrap();
                let k = bytes.len() / 2;
                bytes[k] ^= 0x55;
                fs::write(&a, bytes).unwrap();
                a
            },
            "checksum mismatch",
        ),
        (
            "a path that leaves the folder",
            |d| written_release_with(d, TARGET, "../escaped"),
            "a path it should not",
        ),
        (
            "a path that leaves the folder through the editor's",
            |d| written_release_with(d, TARGET, "ui/../../escaped"),
            "a path it should not",
        ),
        (
            "a file a release does not hold",
            |d| {
                staged(d);
                fs::write(d.join("post-install.sh"), "rm -rf /\n").unwrap();
                archive_of(
                    d,
                    &["helmsman-plc", "helmsman-plc.service", "ui", "post-install.sh"],
                )
            },
            "a file it should not",
        ),
        (
            "a symbolic link in the editor",
            |d| {
                staged(d);
                std::os::unix::fs::symlink("/etc/passwd", d.join("ui/passwd.html")).unwrap();
                archive_of(d, &["helmsman-plc", "helmsman-plc.service", "ui"])
            },
            "symbolic link",
        ),
        (
            "no box",
            |d| {
                staged(d);
                archive_of(d, &["helmsman-plc.service", "ui"])
            },
            "holds no helmsman-plc",
        ),
        (
            "no editor",
            |d| {
                pieces(d, "x");
                fs::write(d.join("helmsman-plc.service"), "[Unit]\n").unwrap();
                archive_of(d, &["helmsman-plc", "helmsman-plc.service"])
            },
            "holds no editor",
        ),
        (
            "not an archive",
            |d| {
                let a = d.join(format!("helmsman-{TARGET}.tar.gz"));
                fs::write(&a, "<html>404 Not Found</html>").unwrap();
                a
            },
            "nothing installed",
        ),
    ];
    for (what, make, says) in cases {
        let root = fresh("root");
        let archive = make(&fresh("bad"));
        let out = install(&root, &["--local", archive.to_str().unwrap()]);
        assert!(!out.status.success(), "{what}: {}", said(&out));
        assert!(said(&out).contains(says), "{what}: {}", said(&out));
        assert_eq!(tree(&root), Vec::<String>::new(), "{what}: nothing is installed");
    }
}

#[test]
fn a_tag_that_is_not_a_release_tag_or_a_machine_with_no_release_is_refused_before_any_download() {
    for tag in [
        "0.1.0",
        "v",
        "latest",
        "v1/../../evil",
        "v1.0.0/x",
        "v1 0",
        "v1;id",
        "v1$(id)",
        "-v1",
    ] {
        let root = fresh("root");
        // No network is reached: curl is not on this PATH's refusal path,
        // and a tag that passed would fail on the download instead.
        let out = install(&root, &[tag]);
        assert!(!out.status.success(), "{tag}: {}", said(&out));
        let text = said(&out);
        assert!(
            text.contains("not a release tag")
                || text.contains("unknown option")
                || text.contains("install.sh"),
            "{tag}: {text}"
        );
        assert!(!text.contains("fetching"), "{tag}: nothing is fetched: {text}");
        assert_eq!(tree(&root), Vec::<String>::new(), "{tag}");
    }
    let root = fresh("root");
    let archive = packed("x");
    let out = run(installer(&root, "Linux", "riscv64").args(["--local", archive.to_str().unwrap()]));
    assert!(!out.status.success());
    assert!(
        said(&out).contains("unsupported machine: riscv64"),
        "{}",
        said(&out)
    );
    assert_eq!(tree(&root), Vec::<String>::new());
    // A tag and a file at once, or neither, is a usage error.
    let both = install(&root, &["v0.1.0", "--local", archive.to_str().unwrap()]);
    assert!(
        !both.status.success() && said(&both).contains("not both"),
        "{}",
        said(&both)
    );
    assert!(!install(&root, &[]).status.success());
}

#[test]
fn an_archive_without_its_checksum_is_installed_with_a_warning_and_the_packer_refuses_what_it_cannot_pack() {
    let root = fresh("root");
    let archive = packed("unsummed");
    fs::remove_file(format!("{}.sha256", archive.display())).unwrap();
    let out = install(&root, &["--local", archive.to_str().unwrap()]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("WARNING: no .sha256"), "{}", said(&out));

    let dir = fresh("pack");
    let (bin, ui) = pieces(&dir, "x");
    let pack = |target: &str, bin: &Path, ui: &Path| {
        run(Command::new("bash")
            .arg(repo().join("scripts/package-release.sh"))
            .args([
                target.as_ref(),
                bin.as_os_str(),
                ui.as_os_str(),
                dir.join("out").as_os_str(),
            ]))
    };
    assert!(!pack("x86_64-pc-windows-msvc", &bin, &ui).status.success());
    assert!(!pack(TARGET, &dir.join("missing"), &ui).status.success());
    assert!(!pack(TARGET, &bin, &dir.join("no-ui")).status.success());
    assert!(!dir.join("out").join(format!("helmsman-{TARGET}.tar.gz")).exists());
}

#[test]
fn the_packer_packs_a_mac_release_without_a_unit_and_still_refuses_any_other_target() {
    // A Mac has no systemd: its archive is the box and the editor, exactly.
    let mac = packed_for(MAC, "mac");
    assert_eq!(
        members(&mac),
        [
            "helmsman-plc",
            "ui",
            "ui/assets",
            "ui/assets/app.wasm",
            "ui/index.html"
        ]
    );
    assert!(
        PathBuf::from(format!("{}.sha256", mac.display())).is_file(),
        "a checksum beside the Mac archive"
    );
    // The other Linux release is as it was: the box, its unit, the editor.
    let arm = packed_for("aarch64-unknown-linux-musl", "arm");
    assert_eq!(
        members(&arm),
        [
            "helmsman-plc",
            "helmsman-plc.service",
            "ui",
            "ui/assets",
            "ui/assets/app.wasm",
            "ui/index.html"
        ]
    );

    let dir = fresh("pack");
    let (bin, ui) = pieces(&dir, "x");
    for target in [
        "x86_64-apple-darwin",
        "aarch64-apple-ios",
        "aarch64-apple-darwin-x",
        "AARCH64-APPLE-DARWIN",
        "../aarch64-apple-darwin",
        "aarch64-pc-windows-msvc",
        "",
    ] {
        let out = run(Command::new("bash")
            .arg(repo().join("scripts/package-release.sh"))
            .args([
                target.as_ref(),
                bin.as_os_str(),
                ui.as_os_str(),
                dir.join("out").as_os_str(),
            ]));
        assert_eq!(out.status.code(), Some(2), "{target:?}: {}", said(&out));
        assert_eq!(
            tree(&dir.join("out")),
            Vec::<String>::new(),
            "{target:?}: nothing packed"
        );
    }
}

#[test]
fn a_mac_release_installs_the_box_and_the_editor_and_no_service_and_says_how_to_start_it() {
    for machine in ["arm64", "aarch64"] {
        let root = fresh("root");
        // The installer runs as root; the folder it names for the projects
        // is the user's, and it never touches it.
        let home = fresh("home");
        let first = packed_for(MAC, "first");
        let out = run(installer(&root, "Darwin", machine)
            .env("HOME", &home)
            .args(["--local", first.to_str().unwrap()]));
        let text = said(&out);
        assert!(out.status.success(), "{machine}: {text}");
        assert!(text.contains("verifying sha256"), "{machine}: {text}");
        assert_eq!(
            tree(&root),
            [
                "usr/local/bin/helmsman-plc",
                "usr/local/share/helmsman-plc/ui/assets/app.wasm",
                "usr/local/share/helmsman-plc/ui/index.html",
            ],
            "{machine}: the box and the editor, and nothing under etc: {text}"
        );
        assert_eq!(
            tree(&home),
            Vec::<String>::new(),
            "{machine}: the home folder is left alone"
        );
        let bin = root.join("usr/local/bin/helmsman-plc");
        assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        let ran = run(&mut Command::new(&bin));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "first\n");

        // What it says: no service, and the command that starts Helmsman with
        // the real paths (not the test root's), for the user to type as
        // themselves, so `$HOME` is left for their shell to expand.
        assert!(text.contains("No service is installed"), "{machine}: {text}");
        let start = text
            .lines()
            .find(|l| l.contains("helmsman-plc --projects"))
            .unwrap_or_else(|| panic!("{machine}: no start command: {text}"));
        for part in [
            "--state-dir \"$HOME/Library/Application Support/helmsman-plc\"",
            "--api 127.0.0.1:8080",
            "--ui /usr/local/share/helmsman-plc/ui",
        ] {
            assert!(start.contains(part), "{machine}: {part} in {start}");
        }
        assert!(
            !start.contains(root.to_str().unwrap()) && !start.contains(home.to_str().unwrap()),
            "{machine}: {start}"
        );

        // An upgrade replaces the box and the whole editor, leaves nothing
        // half-done behind, and still installs no service.
        let stale = root.join("usr/local/share/helmsman-plc/ui/old-0123.wasm");
        fs::write(&stale, "old").unwrap();
        let second = packed_for(MAC, "second");
        let out = run(installer(&root, "Darwin", machine)
            .env("HOME", &home)
            .args(["--local", second.to_str().unwrap()]));
        assert!(out.status.success(), "{machine}: {}", said(&out));
        let ran = run(&mut Command::new(&bin));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "second\n");
        assert!(!stale.exists(), "{machine}: nothing of the old editor is left");
        assert_eq!(
            tree(&root),
            [
                "usr/local/bin/helmsman-plc",
                "usr/local/share/helmsman-plc/ui/assets/app.wasm",
                "usr/local/share/helmsman-plc/ui/index.html",
            ],
            "{machine}: {}",
            said(&out)
        );
        assert_eq!(tree(&home), Vec::<String>::new());
    }
}

#[test]
fn a_mac_archive_that_is_not_exactly_a_release_installs_nothing() {
    // (what it is, how it is made, what the installer says beside
    // "nothing installed")
    type Make = fn(&Path) -> PathBuf;
    let cases: [(&str, Make, &str); 8] = [
        (
            "a checksum that does not match",
            |_| {
                let a = packed_for(MAC, "tampered");
                let mut bytes = fs::read(&a).unwrap();
                let k = bytes.len() / 2;
                bytes[k] ^= 0x55;
                fs::write(&a, bytes).unwrap();
                a
            },
            "checksum mismatch",
        ),
        (
            "a path that leaves the folder",
            |d| written_release_with(d, MAC, "../escaped"),
            "a path it should not",
        ),
        (
            "a path that leaves the folder through the editor's",
            |d| written_release_with(d, MAC, "ui/../../escaped"),
            "a path it should not",
        ),
        (
            "a file a release does not hold",
            |d| {
                staged_mac(d);
                fs::write(d.join("post-install.sh"), "echo x\n").unwrap();
                archive_named(d, MAC, &["helmsman-plc", "ui", "post-install.sh"])
            },
            "a file it should not",
        ),
        (
            "a symbolic link in the editor",
            |d| {
                staged_mac(d);
                std::os::unix::fs::symlink("/etc/hosts", d.join("ui/hosts.html")).unwrap();
                archive_named(d, MAC, &["helmsman-plc", "ui"])
            },
            "symbolic link",
        ),
        (
            "no box",
            |d| {
                staged_mac(d);
                archive_named(d, MAC, &["ui"])
            },
            "holds no helmsman-plc",
        ),
        (
            "no editor",
            |d| {
                staged_mac(d);
                archive_named(d, MAC, &["helmsman-plc"])
            },
            "holds no editor",
        ),
        (
            "not an archive",
            |d| {
                let a = d.join(format!("helmsman-{MAC}.tar.gz"));
                fs::write(&a, "<html>404 Not Found</html>").unwrap();
                a
            },
            "",
        ),
    ];
    for (what, make, says) in cases {
        let root = fresh("root");
        let archive = make(&fresh("bad"));
        let out = install_mac(&root, &["--local", archive.to_str().unwrap()]);
        let text = said(&out);
        assert!(!out.status.success(), "{what}: {text}");
        assert!(text.contains(says), "{what}: {text}");
        assert!(text.contains("nothing installed"), "{what}: {text}");
        assert_eq!(tree(&root), Vec::<String>::new(), "{what}: nothing is installed");
    }
}

#[test]
fn a_mac_refuses_an_intel_processor_lan_a_linux_release_and_a_bad_tag_and_installs_nothing() {
    let mac = packed_for(MAC, "mac");
    let linux = packed("linux");
    let linux_arm = packed_for("aarch64-unknown-linux-musl", "linux-arm");
    // A Linux release under the Mac release's name is still a Linux release.
    let renamed = {
        let d = fresh("bad");
        staged(&d);
        archive_named(&d, MAC, &["helmsman-plc", "helmsman-plc.service", "ui"])
    };
    let refused = |what: &str, machine: &str, args: &[&str], says: &str| {
        let root = fresh("root");
        let out = run(installer(&root, "Darwin", machine).args(args));
        let text = said(&out);
        assert!(!out.status.success(), "{what}: {text}");
        assert!(text.contains(says), "{what}: {text}");
        assert!(!text.contains("fetching"), "{what}: nothing is fetched: {text}");
        assert_eq!(tree(&root), Vec::<String>::new(), "{what}: nothing is installed");
        text
    };
    for (what, args) in [
        (
            "an Intel Mac, the Mac archive",
            vec!["--local", mac.to_str().unwrap()],
        ),
        (
            "an Intel Mac, a Linux archive",
            vec!["--local", linux.to_str().unwrap()],
        ),
        ("an Intel Mac, a tag", vec!["v0.1.0"]),
    ] {
        let text = refused(what, "x86_64", &args, "Apple Silicon");
        assert!(text.contains("nothing installed"), "{what}: {text}");
    }
    for (what, args) in [
        ("--lan", vec!["--lan", "--local", mac.to_str().unwrap()]),
        ("--lan after", vec!["--local", mac.to_str().unwrap(), "--lan"]),
        ("--lan, a tag", vec!["--lan", "v0.1.0"]),
    ] {
        refused(what, "arm64", &args, "nothing installed");
    }
    for (what, archive) in [
        ("the x86_64 Linux release", &linux),
        ("the aarch64 Linux release", &linux_arm),
        ("a Linux release named as the Mac's", &renamed),
    ] {
        let text = refused(what, "arm64", &["--local", archive.to_str().unwrap()], "Linux");
        assert!(text.contains("nothing installed"), "{what}: {text}");
    }
    for tag in ["0.1.0", "latest", "v1/../../x", "v1;id", "v1$(id)", "-v1"] {
        refused(tag, "arm64", &[tag], "");
    }
}

#[test]
fn linux_refuses_the_mac_release_and_a_system_with_no_release_installs_nothing() {
    let mac = packed_for(MAC, "mac");
    // The Mac release under a Linux release's name is still the Mac's.
    let renamed = {
        let d = fresh("bad");
        staged_mac(&d);
        archive_named(&d, TARGET, &["helmsman-plc", "ui"])
    };
    for (machine, archive) in [("x86_64", &mac), ("aarch64", &mac), ("x86_64", &renamed)] {
        let root = fresh("root");
        let out = run(installer(&root, "Linux", machine).args(["--local", archive.to_str().unwrap()]));
        let text = said(&out);
        assert!(!out.status.success(), "{machine} {}: {text}", archive.display());
        assert!(text.contains("nothing installed"), "{machine}: {text}");
        assert_eq!(tree(&root), Vec::<String>::new(), "{machine}: {text}");
    }
    let linux = packed("linux");
    for system in [
        "FreeBSD",
        "MINGW64_NT-10.0-19045",
        "CYGWIN_NT-10.0",
        "SunOS",
        "Linux Darwin",
    ] {
        for args in [
            vec!["--local", linux.to_str().unwrap()],
            vec!["--local", mac.to_str().unwrap()],
            vec!["v0.1.0"],
        ] {
            let root = fresh("root");
            let out = run(installer(&root, system, "x86_64").args(&args));
            let text = said(&out);
            assert!(!out.status.success(), "{system} {args:?}: {text}");
            assert!(text.contains("nothing installed"), "{system} {args:?}: {text}");
            assert!(!text.contains("fetching"), "{system} {args:?}: {text}");
            assert_eq!(tree(&root), Vec::<String>::new(), "{system} {args:?}: {text}");
        }
    }
}

#[test]
fn without_an_override_the_installer_takes_the_hosts_system() {
    // CI runs this suite on Linux and on a Mac: each takes its own path.
    let root = fresh("root");
    let mut cmd = Command::new("bash");
    cmd.arg(repo().join("scripts/install.sh"))
        .env("HELMSMAN_INSTALL_ROOT", &root)
        .env_remove("HELMSMAN_INSTALL_SYSTEM");
    let (archive, machine, expect_unit) = if cfg!(target_os = "macos") {
        (packed_for(MAC, "host"), "arm64", false)
    } else if cfg!(target_os = "linux") {
        (packed("host"), "x86_64", true)
    } else {
        return; // no release for this host's system
    };
    let out = run(cmd
        .env("HELMSMAN_INSTALL_MACHINE", machine)
        .args(["--local", archive.to_str().unwrap()]));
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(
        root.join("etc/systemd/system/helmsman-plc.service").exists(),
        expect_unit,
        "{}",
        said(&out)
    );
    assert!(root.join("usr/local/bin/helmsman-plc").is_file());
}

/// macOS marks a file a browser saved (`com.apple.quarantine`) and would
/// not start a program installed from it. Only macOS can set the mark, so
/// on any other host there is nothing to check and the test says so as
/// its ignore reason.
#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "only macOS can mark a file as a browser download: nothing to check on this host"
)]
fn on_a_mac_an_archive_a_browser_saved_installs_nothing_and_says_to_use_the_tag() {
    fn mark(file: &Path) {
        let out = run(Command::new("xattr")
            .args(["-w", "com.apple.quarantine", "0083;00000000;Safari;"])
            .arg(file));
        assert!(out.status.success(), "marking {}: {}", file.display(), said(&out));
    }
    fn unmark(file: &Path) {
        let out = run(Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(file));
        assert!(
            out.status.success(),
            "unmarking {}: {}",
            file.display(),
            said(&out)
        );
    }
    let refused = |what: &str, archive: &Path| {
        let root = fresh("root");
        let out = install_mac(&root, &["--local", archive.to_str().unwrap()]);
        let text = said(&out);
        assert!(!out.status.success(), "{what}: {text}");
        for says in ["browser", "tag", "nothing installed"] {
            assert!(text.contains(says), "{what}: says {says:?}: {text}");
        }
        assert!(!text.contains("fetching"), "{what}: nothing is fetched: {text}");
        assert_eq!(tree(&root), Vec::<String>::new(), "{what}: nothing is installed");
    };

    let mac = packed_for(MAC, "saved");
    mark(&mac);
    refused("the Mac release, saved by a browser", &mac);

    // Where a browser saves it: a folder whose name has a space.
    let downloads = fresh("saved").join("My Downloads");
    fs::create_dir_all(&downloads).unwrap();
    let spaced = downloads.join(format!("helmsman-{MAC}.tar.gz"));
    fs::copy(&mac, &spaced).unwrap();
    fs::copy(
        mac.with_extension("gz.sha256"),
        spaced.with_extension("gz.sha256"),
    )
    .unwrap();
    mark(&spaced);
    refused("under a folder with a space in its name", &spaced);

    // The mark is on the file, whatever name reaches it.
    let linked = fresh("link");
    let link = linked.join(format!("helmsman-{MAC}.tar.gz"));
    std::os::unix::fs::symlink(&mac, &link).unwrap();
    std::os::unix::fs::symlink(mac.with_extension("gz.sha256"), link.with_extension("gz.sha256")).unwrap();
    refused("through a symbolic link", &link);

    // A Mac with no `xattr` command cannot read the mark: the check does
    // not apply and the archive installs as before.
    let path = fresh("path");
    for dir in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let to = path.join(e.file_name());
            if e.file_name() != "xattr" && !to.exists() {
                std::os::unix::fs::symlink(e.path(), to).unwrap();
            }
        }
    }
    let root = fresh("root");
    let out = run(installer(&root, "Darwin", "arm64")
        .env("PATH", &path)
        .args(["--local", mac.to_str().unwrap()]));
    assert!(out.status.success(), "no xattr: {}", said(&out));
    assert!(
        root.join("usr/local/bin/helmsman-plc").is_file(),
        "no xattr: {}",
        said(&out)
    );

    // Linux never looks at the mark.
    let linux = packed("saved");
    mark(&linux);
    let root = fresh("root");
    let out = install(&root, &["--local", linux.to_str().unwrap()]);
    assert!(out.status.success(), "Linux: {}", said(&out));
    assert!(
        root.join("etc/systemd/system/helmsman-plc.service").is_file(),
        "Linux: {}",
        said(&out)
    );

    // The same archive without the mark installs as before.
    unmark(&mac);
    let root = fresh("root");
    let out = install_mac(&root, &["--local", mac.to_str().unwrap()]);
    assert!(out.status.success(), "unmarked: {}", said(&out));
    assert!(
        root.join("usr/local/share/helmsman-plc/ui/index.html").is_file(),
        "unmarked: {}",
        said(&out)
    );
}
