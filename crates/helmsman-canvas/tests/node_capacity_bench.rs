//! The Skipper capacity bench (scripts/node-capacity-bench.py), held from
//! the outside to what it promises without a board on the desk:
//!
//! - `gen` writes, for every rung the ladder (scripts/node-capacity-ladder.sh)
//!   loads, a map the node's parser takes and a probe program the node's
//!   compiler takes, which fit one program slot together and whose ports
//!   bind to the map's points the right way round; a rung past the device
//!   cap is refused and leaves nothing behind.
//! - The probe program, run here with a loop's input following its output
//!   after a known number of scans, counts each loop in the bin of that
//!   number, counts nothing during its warm-up and counts a loop that
//!   never answers as lost.
//! - `sim` is a Modbus TCP device whose inputs read back what was written
//!   to its outputs; `--port` says where its first device listens, the
//!   others on the ports after it, and `--stats` keeps each device's count.
//!
//! This crate's tests are where helmsman-iec and helmsman-nodecore already
//! meet, so the file lives here and adds no dependency. Loopback only: no
//! test here reaches a device.

#![allow(clippy::format_push_string)] // a failure's message, built a line at a time

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use helmsman_iec::{Image, ImageSizes, PortDir, Program, Value, compile};
use helmsman_nodecore::iomap::{self, Dir, IMAGE_BYTES, IoMap, MAX_DEVICES, MAX_POINTS};
use helmsman_nodecore::ioplan::bindings;
use helmsman_nodecore::program::{MAX_SOURCE, SLOT_LEN, encode};

/// What the node compiles a program against
/// (crates/helmsman-node-p4/src/bin/node.rs).
const SIZES: ImageSizes = ImageSizes {
    i: IMAGE_BYTES,
    q: IMAGE_BYTES,
    m: 64,
};

/// The probe's warm-up: 30 s of 10 ms scans in which nothing is counted.
const WARM_SCANS: usize = 3000;
/// A loop whose input has not followed after this many scans is given up.
const GIVE_UP_SCANS: usize = 300;
/// Where the ladder's simulated devices listen (`--where ports:ADDR`).
const SIM_HOST: [u8; 4] = [192, 168, 33, 10];
const MURR: &str = "192.168.33.61";
/// The histogram outputs, in order of their bins.
const BINS: [&str; 8] = ["H1", "H2", "H3", "H4", "H5", "H10", "H20", "HMORE"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The interpreter the bench is written for: Apple's on a Mac (the script's
/// own header says why), `python3` from the PATH elsewhere.
fn python() -> Option<PathBuf> {
    let apple = Path::new("/usr/bin/python3");
    if apple.exists() {
        return Some(apple.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("python3"))
        .find(|p| p.is_file())
}

/// The interpreter, or a printed reason and `None`: the caller returns.
fn python_or_skip(test: &str) -> Option<PathBuf> {
    let found = python();
    if found.is_none() {
        println!("{test}: skipped, no python3 at /usr/bin/python3 or on the PATH");
    }
    found
}

fn bench(py: &Path) -> Command {
    let mut c = Command::new(py);
    c.current_dir(repo())
        .arg("-I")
        .arg("scripts/node-capacity-bench.py");
    c
}

/// A folder of this test's own, removed when it goes.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "helmsman-node-capacity-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One `gen` invocation.
#[derive(Debug, Clone, Copy)]
struct Shape {
    real: &'static str,
    sims: usize,
    /// `--where`; `None` leaves the default.
    place: Option<&'static str>,
    murr: bool,
    jumper: bool,
    fill: bool,
}

impl Shape {
    const fn rung(sims: usize, place: &'static str) -> Self {
        Self {
            real: "mdrive,e1213",
            sims,
            place: Some(place),
            murr: false,
            jumper: false,
            fill: true,
        }
    }

    const fn murr(sims: usize, place: &'static str, jumper: bool) -> Self {
        Self {
            real: "mdrive,e1213,murr",
            sims,
            place: Some(place),
            murr: true,
            jumper,
            fill: true,
        }
    }

    fn reals(self) -> usize {
        self.real.split(',').count()
    }

    /// The loops the rung measures: the E1213's, one per simulated device,
    /// and the IMPACT67's when its jumper is in.
    fn loops(self) -> usize {
        usize::from(self.real.split(',').any(|r| r == "e1213")) + self.sims + usize::from(self.jumper)
    }

    fn args(self, out: &Path) -> Vec<String> {
        let mut a = vec![
            "gen".to_owned(),
            "--real".to_owned(),
            self.real.to_owned(),
            "--sims".to_owned(),
            self.sims.to_string(),
        ];
        if let Some(place) = self.place {
            a.extend(["--where".to_owned(), place.to_owned()]);
        }
        if self.murr {
            a.extend(["--murr".to_owned(), MURR.to_owned()]);
        }
        if self.jumper {
            a.push("--murr-jumper".to_owned());
        }
        if !self.fill {
            a.push("--no-fill".to_owned());
        }
        a.extend(["--out".to_owned(), out.display().to_string()]);
        a
    }
}

/// What a `gen` left: its exit, what it said, and the two files if there.
struct Generated {
    output: Output,
    map: Option<String>,
    source: Option<String>,
    /// Everything under the `--out` folder, if it was made.
    left: Vec<PathBuf>,
}

impl Generated {
    fn said(&self) -> String {
        format!(
            "exit {:?}\nstdout: {}\nstderr: {}",
            self.output.status.code(),
            String::from_utf8_lossy(&self.output.stdout),
            String::from_utf8_lossy(&self.output.stderr)
        )
    }

    /// The loops named on the `loops:` part of what `gen` printed.
    fn loops(&self) -> Vec<String> {
        let stdout = String::from_utf8_lossy(&self.output.stdout);
        stdout.split_once("loops:").map_or_else(Vec::new, |(_, rest)| {
            rest.lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        })
    }
}

fn generate(py: &Path, shape: Shape) -> Generated {
    let scratch = Scratch::new();
    let out = scratch.0.join("rung");
    let output = bench(py)
        .args(shape.args(&out))
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("{}: {e}", py.display()));
    let left = std::fs::read_dir(&out)
        .map(|entries| entries.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    Generated {
        output,
        map: std::fs::read_to_string(out.join("io.map")).ok(),
        source: std::fs::read_to_string(out.join("main.st")).ok(),
        left,
    }
}

/// Every rung the ladder loads.
fn ladder() -> Vec<Shape> {
    let mut shapes = Vec::new();
    for place in ["ports:192.168.33.10", "aliases"] {
        for sims in [0, 4, 8, 14] {
            shapes.push(Shape::rung(sims, place));
        }
        for sims in [0, 13] {
            for jumper in [false, true] {
                shapes.push(Shape::murr(sims, place, jumper));
            }
        }
    }
    shapes
}

/// The rung as the node would take it: parsed, compiled, sized and bound.
/// Returns the first thing wrong with it.
#[allow(clippy::too_many_lines)] // one rung's whole contract, read top to bottom
fn check(shape: Shape, got: &Generated) -> Result<(), String> {
    if !got.output.status.success() {
        return Err("gen did not exit 0".to_owned());
    }
    let (Some(map_text), Some(source)) = (&got.map, &got.source) else {
        return Err(format!(
            "io.map or main.st is missing; the folder holds {:?}",
            got.left
        ));
    };

    let map: IoMap = iomap::parse(map_text).map_err(|bad| format!("the node refuses the map: {bad:?}"))?;
    let want_devices = shape.reals() + shape.sims;
    if map.devices.len() != want_devices {
        return Err(format!(
            "{} devices in the map, {want_devices} asked for",
            map.devices.len()
        ));
    }
    if map.devices.len() > MAX_DEVICES {
        return Err(format!(
            "{} devices, a node drives {MAX_DEVICES}",
            map.devices.len()
        ));
    }
    if map.points.len() > MAX_POINTS {
        return Err(format!("{} points, a node holds {MAX_POINTS}", map.points.len()));
    }

    // Every device at its own endpoint, the simulated ones where asked.
    let mut endpoints: Vec<([u8; 4], u16)> = map.devices.iter().map(|d| (d.host, d.port)).collect();
    endpoints.sort_unstable();
    endpoints.dedup();
    if endpoints.len() != map.devices.len() {
        return Err("two devices share one address and port".to_owned());
    }
    let placed = match shape.place {
        Some("aliases") => map
            .devices
            .iter()
            .filter(|d| d.host[..3] == [192, 168, 34])
            .count(),
        Some(_) => map.devices.iter().filter(|d| d.host == SIM_HOST).count(),
        None => shape.sims,
    };
    // On one address the simulated devices take the ports from the
    // simulator's default up, one each, in the map's order.
    if shape.place.is_some_and(|place| place.starts_with("ports:")) {
        let ports: Vec<u16> = map
            .devices
            .iter()
            .filter(|d| d.host == SIM_HOST)
            .map(|d| d.port)
            .collect();
        let want: Vec<u16> = (SIM_PORT..).take(shape.sims).collect();
        if ports != want {
            return Err(format!(
                "the simulated devices are on ports {ports:?}, a simulator started as the ladder starts it listens on {want:?}"
            ));
        }
    }
    if placed != shape.sims {
        return Err(format!(
            "{placed} devices where the simulated ones were asked for ({:?}), {} wanted",
            shape.place, shape.sims
        ));
    }

    let program = compile(source, SIZES)
        .map_err(|errors| format!("the node's compiler refuses the program: {errors:?}"))?;
    let together = map_text.len() + source.len();
    if together > MAX_SOURCE {
        return Err(format!(
            "map and program are {together} bytes, a slot holds {MAX_SOURCE}"
        ));
    }
    let mut frame = vec![0xFF_u8; SLOT_LEN];
    encode(program.name(), source, map_text, false, 1, &mut frame)
        .map_err(|big| format!("the node cannot store it: {big}"))?;

    // A port named as a point binds to it, in the port's own direction.
    let ports = program.ports();
    let named: Vec<(&str, bool)> = ports
        .iter()
        .map(|p| (p.name.as_str(), p.dir == PortDir::Input))
        .collect();
    let bound = bindings(&map, &named);
    for (k, port) in ports.iter().enumerate() {
        let shares_a_name = map.points.iter().any(|p| p.name.eq_ignore_ascii_case(&port.name));
        let binding = bound.iter().find(|(pi, _)| *pi == k);
        match binding {
            None if shares_a_name => {
                return Err(format!(
                    "{:?} port {} names a map point of the other direction and binds to nothing",
                    port.dir, port.name
                ));
            }
            Some(&(_, point)) => {
                let want = if port.dir == PortDir::Input {
                    Dir::In
                } else {
                    Dir::Out
                };
                if map.points[point].dir != want {
                    return Err(format!("port {} bound against its direction", port.name));
                }
            }
            None => {}
        }
    }

    // Each loop gen names has both of its ends on one device.
    let loops = got.loops();
    if loops.len() != shape.loops() {
        return Err(format!("loops {loops:?}, {} expected", shape.loops()));
    }
    for name in &loops {
        let end = |suffixes: &[&str], is_input: bool| {
            ports.iter().enumerate().find_map(|(k, port)| {
                let fits = (port.dir == PortDir::Input) == is_input
                    && suffixes
                        .iter()
                        .any(|s| port.name.eq_ignore_ascii_case(&format!("{name}{s}")));
                let point = bound.iter().find(|(pi, _)| *pi == k)?.1;
                fits.then_some(map.points[point].device)
            })
        };
        let out_device =
            end(&["_o"], false).ok_or(format!("loop {name}: no output port bound to the map"))?;
        let in_device =
            end(&["_i", "_s"], true).ok_or(format!("loop {name}: no input port bound to the map"))?;
        if out_device != in_device {
            return Err(format!(
                "loop {name}: its output and its input are on two devices"
            ));
        }
    }
    Ok(())
}

#[test]
fn every_ladder_rung_is_a_map_and_a_program_the_node_takes() {
    let Some(py) = python_or_skip("every_ladder_rung_is_a_map_and_a_program_the_node_takes") else {
        return;
    };
    let mut wrong = Vec::new();
    for shape in ladder() {
        let got = generate(&py, shape);
        if let Err(why) = check(shape, &got) {
            wrong.push(format!(
                "{shape:?}\n  {why}\n  {}",
                got.said().replace('\n', "\n  ")
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} rung(s) the node would not take:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_rung_without_the_fill_points_is_still_one_the_node_takes_and_is_no_bigger() {
    let Some(py) =
        python_or_skip("a_rung_without_the_fill_points_is_still_one_the_node_takes_and_is_no_bigger")
    else {
        return;
    };
    for sims in [0, 4, 14] {
        let full = Shape::rung(sims, "ports:192.168.33.10");
        let bare = Shape { fill: false, ..full };
        let with_fill = generate(&py, full);
        let without = generate(&py, bare);
        check(bare, &without).unwrap_or_else(|why| panic!("{bare:?}: {why}\n{}", without.said()));
        check(full, &with_fill).unwrap_or_else(|why| panic!("{full:?}: {why}\n{}", with_fill.said()));
        let points = |g: &Generated| iomap::parse(g.map.as_deref().unwrap()).unwrap().points.len();
        // Two points a loop, and the drive's two that close no loop.
        assert!(
            points(&without) <= points(&with_fill),
            "sims {sims}: {} points without the fill, {} with it",
            points(&without),
            points(&with_fill)
        );
        assert_eq!(
            without.loops(),
            with_fill.loops(),
            "sims {sims}: the fill points changed which loops are measured"
        );
    }
}

/// A refusal: a non-zero exit, a reason on stderr, and no map or program.
fn assert_refused(shape: Shape, got: &Generated, reason: &str) {
    assert!(
        !got.output.status.success(),
        "{shape:?} was taken ({reason})\n{}",
        got.said()
    );
    assert_ne!(
        got.output.status.code(),
        None,
        "{shape:?} died of a signal\n{}",
        got.said()
    );
    assert!(
        !String::from_utf8_lossy(&got.output.stderr).trim().is_empty(),
        "{shape:?} was refused without a word ({reason})\n{}",
        got.said()
    );
    assert!(
        !String::from_utf8_lossy(&got.output.stderr).contains("Traceback"),
        "{shape:?} was refused with a stack trace, not a reason\n{}",
        got.said()
    );
    assert!(
        got.map.is_none() && got.source.is_none(),
        "{shape:?} was refused and still left files: {:?}\n{}",
        got.left,
        got.said()
    );
}

#[test]
fn more_devices_than_a_node_drives_is_refused_and_writes_nothing() {
    let Some(py) = python_or_skip("more_devices_than_a_node_drives_is_refused_and_writes_nothing") else {
        return;
    };
    let over = [
        Shape::rung(20, "aliases"),
        Shape::rung(20, "ports:192.168.33.10"),
        // One past the cap: 2 real and 15 simulated, 3 real and 14.
        Shape::rung(MAX_DEVICES - 1, "aliases"),
        Shape::murr(MAX_DEVICES - 2, "ports:192.168.33.10", true),
    ];
    for shape in over {
        let got = generate(&py, shape);
        assert_refused(shape, &got, "more than the device cap");
    }
}

#[test]
fn the_impact67_without_its_address_is_refused() {
    let Some(py) = python_or_skip("the_impact67_without_its_address_is_refused") else {
        return;
    };
    for real in ["murr", "mdrive,e1213,murr"] {
        for jumper in [false, true] {
            let shape = Shape {
                real,
                sims: 0,
                place: None,
                murr: false,
                jumper,
                fill: true,
            };
            let got = generate(&py, shape);
            assert_refused(shape, &got, "murr with no --murr");
        }
    }
}

// ---- the probe program, run on the host ----

/// The biggest rung's program and the loops it measures, generated once.
fn probe_source() -> Option<&'static (String, Vec<String>)> {
    static SOURCE: OnceLock<Option<(String, Vec<String>)>> = OnceLock::new();
    SOURCE
        .get_or_init(|| {
            let py = python()?;
            let shape = Shape::rung(14, "ports:192.168.33.10");
            let got = generate(&py, shape);
            let source = got
                .source
                .clone()
                .unwrap_or_else(|| panic!("{shape:?} wrote no program\n{}", got.said()));
            Some((source, got.loops()))
        })
        .as_ref()
}

/// How a loop's input answers its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    /// The input shows the output `k` scans after the scan that wrote it.
    After(usize),
    /// The input always shows the opposite of the output.
    Never,
}

struct Loop {
    name: String,
    output: String,
    input: String,
    /// The input is a status word whose bit 0 is the output's state.
    word: bool,
    wire: Wire,
    /// The output after each scan so far.
    was: Vec<bool>,
}

/// The probe program with every loop closed here instead of by a device.
struct Rig {
    program: Program,
    image: Image,
    loops: Vec<Loop>,
    scans: usize,
}

impl Rig {
    fn new(wire: impl Fn(usize) -> Wire) -> Option<Self> {
        let (source, names) = probe_source()?;
        let program =
            compile(source, SIZES).unwrap_or_else(|e| panic!("the probe program does not compile: {e:?}"));
        let ports = program.ports();
        assert!(!names.is_empty(), "gen named no loops");
        let loops = names
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let output = ports
                    .iter()
                    .find(|p| p.dir == PortDir::Output && p.name.eq_ignore_ascii_case(&format!("{name}_o")))
                    .unwrap_or_else(|| panic!("loop {name} has no output port"));
                let input = ports
                    .iter()
                    .find(|p| {
                        p.dir == PortDir::Input
                            && (p.name.eq_ignore_ascii_case(&format!("{name}_i"))
                                || p.name.eq_ignore_ascii_case(&format!("{name}_s")))
                    })
                    .unwrap_or_else(|| panic!("loop {name} has no input port"));
                Loop {
                    name: name.clone(),
                    output: output.name.clone(),
                    input: input.name.clone(),
                    word: input.ty != helmsman_iec::Ty::Bool,
                    wire: wire(k),
                    was: Vec::new(),
                }
            })
            .collect();
        Some(Self {
            program,
            image: Image::new(SIZES),
            loops,
            scans: 0,
        })
    }

    fn scan(&mut self) {
        let now = self.scans;
        for l in &self.loops {
            let at = |back: usize| now.checked_sub(back).is_some_and(|i| l.was[i]);
            let shown = match l.wire {
                Wire::After(k) => at(k),
                Wire::Never => !at(1),
            };
            let value = if l.word {
                Value::Int(i128::from(shown))
            } else {
                Value::Bool(shown)
            };
            self.program
                .set_input(&l.input, value)
                .unwrap_or_else(|e| panic!("input {}: {e:?}", l.input));
        }
        let at = Duration::from_millis(10) * u32::try_from(now).unwrap();
        self.program
            .scan_at(&mut self.image, at)
            .unwrap_or_else(|fault| panic!("scan {now} faulted: {fault:?}"));
        self.scans += 1;
        for l in &mut self.loops {
            let on = match self.program.get(&l.output) {
                Some(Value::Bool(on)) => on,
                other => panic!("output {} reads {other:?}", l.output),
            };
            l.was.push(on);
        }
    }

    fn run(&mut self, scans: usize) {
        for _ in 0..scans {
            self.scan();
        }
    }

    fn count(&self, name: &str) -> i128 {
        match self.program.get(name) {
            Some(Value::Int(n)) => n,
            other => panic!("{name} reads {other:?}"),
        }
    }

    fn bins(&self) -> [i128; 8] {
        BINS.map(|b| self.count(b))
    }

    /// The scans in which loop `l` changed its output.
    fn changes(&self, l: &Loop) -> Vec<usize> {
        (0..self.scans)
            .filter(|&s| l.was[s] != (s > 0 && l.was[s - 1]))
            .collect()
    }

    /// The round trips that ended after the warm-up, a loop at a time:
    /// each change of an output whose answer came, `k` scans on, in a scan
    /// past the warm-up that has been run.
    fn completed(&self) -> Vec<usize> {
        self.loops
            .iter()
            .map(|l| match l.wire {
                Wire::After(k) => self
                    .changes(l)
                    .into_iter()
                    .filter(|s| (WARM_SCANS..self.scans).contains(&(s + k)))
                    .count(),
                Wire::Never => 0,
            })
            .collect()
    }

    /// The loops given up after the warm-up: each change of an output that
    /// had no answer `GIVE_UP_SCANS` on, in a scan past the warm-up.
    fn given_up(&self) -> usize {
        self.loops
            .iter()
            .filter(|l| l.wire == Wire::Never)
            .map(|l| {
                self.changes(l)
                    .into_iter()
                    .filter(|s| (WARM_SCANS..self.scans).contains(&(s + GIVE_UP_SCANS)))
                    .count()
            })
            .sum()
    }

    fn state(&self) -> String {
        let mut s = format!(
            "after {} scans: N {} LOST {} WORST {}",
            self.scans,
            self.count("N"),
            self.count("LOST"),
            self.count("WORST")
        );
        for (name, n) in BINS.iter().zip(self.bins()) {
            s += &format!(" {name} {n}");
        }
        for l in &self.loops {
            s += &format!(
                "\n  {} {:?}: W_{} {}",
                l.name,
                l.wire,
                l.name,
                self.count(&format!("W_{}", l.name))
            );
        }
        s
    }
}

/// The bin a round trip of `k` scans belongs in.
fn bin(k: usize) -> usize {
    match k {
        0..=1 => 0,
        2..=5 => k - 1,
        6..=10 => 5,
        11..=20 => 6,
        _ => 7,
    }
}

fn as_count(n: usize) -> i128 {
    i128::try_from(n).unwrap()
}

/// Holds the rig's counters to what its wires say they must be.
fn assert_counts(rig: &Rig) {
    let completed = rig.completed();
    let mut bins = [0_i128; 8];
    let mut worst = 0;
    for (l, &n) in rig.loops.iter().zip(&completed) {
        let Wire::After(k) = l.wire else { continue };
        bins[bin(k)] += as_count(n);
        let own = if n > 0 { k } else { 0 };
        worst = worst.max(own);
        assert_eq!(
            rig.count(&format!("W_{}", l.name)),
            as_count(own),
            "loop {} answers after {k} scans and completed {n} time(s): its own worst\n{}",
            l.name,
            rig.state()
        );
    }
    assert_eq!(rig.bins(), bins, "the histogram\n{}", rig.state());
    assert_eq!(
        rig.count("N"),
        as_count(completed.iter().sum()),
        "N, the loops completed\n{}",
        rig.state()
    );
    assert_eq!(rig.count("WORST"), as_count(worst), "WORST\n{}", rig.state());
    assert_eq!(
        rig.count("LOST"),
        as_count(rig.given_up()),
        "LOST\n{}",
        rig.state()
    );
}

#[test]
fn a_loop_that_answers_after_k_scans_is_counted_in_the_bin_for_k() {
    for k in [1, 2, 3, 4, 5, 6, 10, 11, 20, 21, 299] {
        let Some(mut rig) = Rig::new(|_| Wire::After(k)) else {
            println!("a_loop_that_answers_after_k_scans_is_counted_in_the_bin_for_k: skipped, no python3");
            return;
        };
        rig.run(WARM_SCANS + 1500);
        assert_counts(&rig);
        // Not vacuous: every loop went round, and all of them in one bin.
        let n = rig.count("N");
        assert!(
            n >= as_count(rig.loops.len()),
            "k {k}: fewer round trips than loops\n{}",
            rig.state()
        );
        assert_eq!(
            rig.bins()[bin(k)],
            n,
            "k {k}: all in {}\n{}",
            BINS[bin(k)],
            rig.state()
        );
        assert_eq!(rig.count("WORST"), as_count(k), "k {k}\n{}", rig.state());
        assert_eq!(rig.count("LOST"), 0, "k {k}\n{}", rig.state());
    }
}

#[test]
fn loops_of_different_lengths_each_land_in_their_own_bin() {
    const DELAYS: [usize; 11] = [1, 7, 2, 21, 3, 12, 4, 40, 5, 10, 20];
    for round in 0..DELAYS.len() {
        let Some(mut rig) = Rig::new(|l| Wire::After(DELAYS[(l + round) % DELAYS.len()])) else {
            println!("loops_of_different_lengths_each_land_in_their_own_bin: skipped, no python3");
            return;
        };
        rig.run(WARM_SCANS + 1000);
        assert_counts(&rig);
        assert!(
            rig.completed().iter().all(|&n| n > 0),
            "round {round}: a loop never went round\n{}",
            rig.state()
        );
    }
}

#[test]
fn nothing_is_counted_during_the_warm_up() {
    for wire in [Wire::After(1), Wire::After(3), Wire::After(25), Wire::Never] {
        let Some(mut rig) = Rig::new(|_| wire) else {
            println!("nothing_is_counted_during_the_warm_up: skipped, no python3");
            return;
        };
        for _ in 0..WARM_SCANS {
            rig.scan();
            let quiet = rig.count("N") == 0
                && rig.count("LOST") == 0
                && rig.count("WORST") == 0
                && rig.bins() == [0; 8]
                && rig.loops.iter().all(|l| rig.count(&format!("W_{}", l.name)) == 0);
            assert!(quiet, "{wire:?}: counted inside the warm-up\n{}", rig.state());
        }
        // The outputs did move in that time, so there was something to count.
        assert!(
            rig.loops.iter().all(|l| !rig.changes(l).is_empty()),
            "{wire:?}: an output never changed in the warm-up\n{}",
            rig.state()
        );
    }
}

#[test]
fn a_loop_that_never_answers_is_lost_and_never_counted() {
    let Some(mut rig) = Rig::new(|_| Wire::Never) else {
        println!("a_loop_that_never_answers_is_lost_and_never_counted: skipped, no python3");
        return;
    };
    rig.run(WARM_SCANS);
    let mut before = rig.count("LOST");
    for _ in 0..2000 {
        rig.scan();
        let lost = rig.count("LOST");
        assert!(lost >= before, "LOST went down\n{}", rig.state());
        before = lost;
    }
    assert_counts(&rig);
    assert!(
        rig.count("LOST") >= as_count(rig.loops.len()),
        "2000 scans without an answer and not every loop was given up once\n{}",
        rig.state()
    );
    assert_eq!(rig.count("N"), 0, "{}", rig.state());
    assert_eq!(rig.bins(), [0; 8], "{}", rig.state());
}

#[test]
fn one_dead_loop_is_lost_while_the_others_are_still_counted() {
    for dead in [0, 1, 14] {
        let Some(mut rig) = Rig::new(|l| if l == dead { Wire::Never } else { Wire::After(2) }) else {
            println!("one_dead_loop_is_lost_while_the_others_are_still_counted: skipped, no python3");
            return;
        };
        assert!(dead < rig.loops.len(), "the rung has {} loops", rig.loops.len());
        rig.run(WARM_SCANS + 2000);
        assert_counts(&rig);
        assert!(rig.count("LOST") > 0, "dead loop {dead}\n{}", rig.state());
        assert!(rig.count("N") > 0, "dead loop {dead}\n{}", rig.state());
        assert_eq!(
            rig.bins()[bin(2)],
            rig.count("N"),
            "dead loop {dead}\n{}",
            rig.state()
        );
        assert_eq!(
            rig.count(&format!("W_{}", rig.loops[dead].name)),
            0,
            "the dead loop has a worst time\n{}",
            rig.state()
        );
    }
}

// ---- the simulated device ----

/// The port `sim` gives its first device when it is not told one, and the
/// port `gen` writes for the first simulated device of a `ports:` map.
const SIM_PORT: u16 = 1502;

/// `count` neighbouring loopback ports nobody listens on, for a simulator
/// of this test's own. Each copy of this test binary works in a block of
/// ports picked by its process id, so six copies at once do not meet, and
/// a port something else already holds is passed over.
fn free_ports(count: u16) -> u16 {
    const BLOCK: u16 = 64;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let block = u16::try_from(std::process::id() % 600).unwrap();
    let base = 10_000 + block * BLOCK;
    loop {
        let offset = u16::try_from(NEXT.fetch_add(usize::from(count), Ordering::Relaxed)).unwrap();
        assert!(
            offset + count <= BLOCK,
            "no {count} free neighbouring ports in {base}..{}",
            base + BLOCK
        );
        let first = base + offset;
        let held: Vec<_> = (first..first + count)
            .map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)))
            .collect();
        if held.iter().all(Result::is_ok) {
            return first;
        }
    }
}

/// A running `sim` with `count` devices on loopback ports of its own;
/// killed when it goes.
struct Sim {
    child: Child,
    port: u16,
    count: u16,
}

impl Sim {
    fn start(py: &Path, count: u16) -> Self {
        Self::start_with(py, count, &[])
    }

    fn start_with(py: &Path, count: u16, more: &[&str]) -> Self {
        Self::at(py, free_ports(count), count, more)
    }

    /// A simulator of `count` devices told to start at `port`.
    fn at(py: &Path, port: u16, count: u16, more: &[&str]) -> Self {
        let child = bench(py)
            .args(["sim", "--where", "ports:127.0.0.1", "--count"])
            .arg(count.to_string())
            .arg("--port")
            .arg(port.to_string())
            .args(more)
            // No Skipper is asked anything by a simulator; were one, it
            // would not be the bench's.
            .env("NODE", "127.0.0.1:1")
            .env_remove("NODE_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("{}: {e}", py.display()));
        Self { child, port, count }
    }

    /// Where device `nth` (from 0) listens.
    fn addr(&self, nth: u16) -> SocketAddr {
        assert!(nth < self.count, "the simulator has {} device(s)", self.count);
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.port + nth))
    }

    /// A connection to device `nth`, as soon as it listens.
    fn connect(&mut self, nth: u16) -> Device {
        let addr = self.addr(nth);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
                stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                stream.set_nodelay(true).unwrap();
                return Device { stream, next: 1 };
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut said = String::new();
                if let Some(mut stderr) = self.child.stderr.take() {
                    let _ = stderr.read_to_string(&mut said);
                }
                panic!("sim ended before it listened on {addr} ({status}): {said}");
            }
            assert!(Instant::now() < deadline, "sim did not listen on {addr} in 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One Modbus TCP connection.
struct Device {
    stream: TcpStream,
    next: u16,
}

impl Device {
    /// Sends `pdu` and returns the reply's, after checking its header
    /// answers this request: the transaction, protocol 0, the unit.
    fn ask(&mut self, pdu: &[u8]) -> Vec<u8> {
        const UNIT: u8 = 1;
        let id = self.next;
        self.next = self.next.wrapping_add(257);
        let mut frame = Vec::new();
        frame.extend(id.to_be_bytes());
        frame.extend([0, 0]);
        frame.extend(u16::try_from(pdu.len() + 1).unwrap().to_be_bytes());
        frame.push(UNIT);
        frame.extend(pdu);
        self.stream.write_all(&frame).unwrap();
        let mut head = [0_u8; 7];
        self.stream
            .read_exact(&mut head)
            .unwrap_or_else(|e| panic!("no reply to {pdu:02x?}: {e}"));
        assert_eq!(
            head[..2],
            id.to_be_bytes(),
            "transaction id of the reply to {pdu:02x?}"
        );
        assert_eq!(head[2..4], [0, 0], "protocol id of the reply to {pdu:02x?}");
        assert_eq!(head[6], UNIT, "unit of the reply to {pdu:02x?}");
        let len = usize::from(u16::from_be_bytes([head[4], head[5]]));
        assert!(
            (2..=254).contains(&len),
            "length {len} in the reply to {pdu:02x?}"
        );
        let mut reply = vec![0_u8; len - 1];
        self.stream
            .read_exact(&mut reply)
            .unwrap_or_else(|e| panic!("short reply to {pdu:02x?}: {e}"));
        reply
    }

    /// Reads `qty` bits with `function` (1 coils, 2 discrete inputs).
    fn bits(&mut self, function: u8, start: u16, qty: u16) -> Vec<bool> {
        let mut pdu = vec![function];
        pdu.extend(start.to_be_bytes());
        pdu.extend(qty.to_be_bytes());
        let reply = self.ask(&pdu);
        let bytes = usize::from(qty).div_ceil(8);
        assert_eq!(reply.len(), 2 + bytes, "reply to {pdu:02x?}: {reply:02x?}");
        assert_eq!(reply[0], function, "reply to {pdu:02x?}: {reply:02x?}");
        assert_eq!(usize::from(reply[1]), bytes, "reply to {pdu:02x?}: {reply:02x?}");
        (0..usize::from(qty))
            .map(|n| reply[2 + n / 8] >> (n % 8) & 1 == 1)
            .collect()
    }

    /// Reads `qty` registers with `function` (3 holding, 4 input).
    fn words(&mut self, function: u8, start: u16, qty: u16) -> Vec<u16> {
        let mut pdu = vec![function];
        pdu.extend(start.to_be_bytes());
        pdu.extend(qty.to_be_bytes());
        let reply = self.ask(&pdu);
        let bytes = usize::from(qty) * 2;
        assert_eq!(reply.len(), 2 + bytes, "reply to {pdu:02x?}: {reply:02x?}");
        assert_eq!(reply[0], function, "reply to {pdu:02x?}: {reply:02x?}");
        assert_eq!(usize::from(reply[1]), bytes, "reply to {pdu:02x?}: {reply:02x?}");
        reply[2..]
            .chunks(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect()
    }

    /// Writes with a request the device must echo (5 and 6), or answer
    /// with the request's first five bytes (15 and 16).
    fn write(&mut self, pdu: &[u8]) {
        let reply = self.ask(pdu);
        assert_eq!(reply, pdu[..5], "reply to the write {pdu:02x?}: {reply:02x?}");
    }

    fn coil(&mut self, n: u16, on: bool) {
        let mut pdu = vec![5];
        pdu.extend(n.to_be_bytes());
        pdu.extend(if on { [0xFF, 0] } else { [0, 0] });
        self.write(&pdu);
    }

    fn coils(&mut self, start: u16, bits: &[bool]) {
        let mut pdu = vec![15];
        pdu.extend(start.to_be_bytes());
        pdu.extend(u16::try_from(bits.len()).unwrap().to_be_bytes());
        let mut packed = vec![0_u8; bits.len().div_ceil(8)];
        for (n, on) in bits.iter().enumerate() {
            packed[n / 8] |= u8::from(*on) << (n % 8);
        }
        pdu.push(u8::try_from(packed.len()).unwrap());
        pdu.extend(packed);
        self.write(&pdu);
    }

    fn register(&mut self, n: u16, value: u16) {
        let mut pdu = vec![6];
        pdu.extend(n.to_be_bytes());
        pdu.extend(value.to_be_bytes());
        self.write(&pdu);
    }

    fn registers(&mut self, start: u16, values: &[u16]) {
        let mut pdu = vec![16];
        pdu.extend(start.to_be_bytes());
        pdu.extend(u16::try_from(values.len()).unwrap().to_be_bytes());
        pdu.push(u8::try_from(values.len() * 2).unwrap());
        for v in values {
            pdu.extend(v.to_be_bytes());
        }
        self.write(&pdu);
    }
}

#[test]
fn the_simulated_device_reads_back_on_its_inputs_what_its_outputs_were_written() {
    let Some(py) =
        python_or_skip("the_simulated_device_reads_back_on_its_inputs_what_its_outputs_were_written")
    else {
        return;
    };
    let mut sim = Sim::start(&py, 1);
    let mut dev = sim.connect(0);

    // Nothing written yet: the points the generated maps use read off and 0.
    assert_eq!(dev.bits(2, 0, 16), [false; 16], "discrete inputs of a new device");
    assert_eq!(dev.bits(1, 0, 16), [false; 16], "coils of a new device");
    assert_eq!(dev.words(4, 0, 8), [0; 8], "input registers of a new device");
    assert_eq!(dev.words(3, 0, 8), [0; 8], "holding registers of a new device");

    // A coil at a time, on and off again; only that input follows.
    for n in [0_u16, 1, 7, 8, 15] {
        dev.coil(n, true);
        let mut want = [false; 16];
        want[usize::from(n)] = true;
        assert_eq!(dev.bits(2, 0, 16), want, "discrete inputs after coil {n} on");
        assert_eq!(dev.bits(1, 0, 16), want, "coils after coil {n} on");
        assert_eq!(dev.bits(2, n, 1), [true], "discrete input {n} alone");
        dev.coil(n, false);
        assert_eq!(
            dev.bits(2, 0, 16),
            [false; 16],
            "discrete inputs after coil {n} off"
        );
    }

    // Several coils in one request, across a byte boundary.
    let pattern = [
        true, false, true, true, false, false, true, false, true, true, false,
    ];
    dev.coils(3, &pattern);
    assert_eq!(
        dev.bits(2, 3, 11),
        pattern,
        "discrete inputs 3..14 after one write of 11 coils"
    );
    assert_eq!(
        dev.bits(1, 3, 11),
        pattern,
        "coils 3..14 after one write of 11 coils"
    );
    assert_eq!(
        dev.bits(2, 0, 3),
        [false; 3],
        "the discrete inputs below the write"
    );
    assert_eq!(
        dev.bits(2, 14, 2),
        [false; 2],
        "the discrete inputs above the write"
    );

    // A register at a time; only that input register follows.
    for (n, value) in [(0_u16, 1_u16), (1, 0xFFFF), (5, 0x1234), (0, 29_999), (7, 0x8000)] {
        dev.register(n, value);
        assert_eq!(
            dev.words(4, n, 1),
            [value],
            "input register {n} after {value:#06x}"
        );
        assert_eq!(
            dev.words(3, n, 1),
            [value],
            "holding register {n} after {value:#06x}"
        );
    }
    assert_eq!(
        dev.words(4, 0, 8),
        [29_999, 0xFFFF, 0, 0, 0, 0x1234, 0, 0x8000],
        "input registers 0..8"
    );

    // Several registers in one request.
    dev.registers(2, &[0xBEEF, 0, 0x00FF, 0xFF00]);
    assert_eq!(
        dev.words(4, 2, 4),
        [0xBEEF, 0, 0x00FF, 0xFF00],
        "input registers 2..6"
    );
    assert_eq!(
        dev.words(3, 2, 4),
        [0xBEEF, 0, 0x00FF, 0xFF00],
        "holding registers 2..6"
    );
    assert_eq!(
        dev.words(4, 0, 2),
        [29_999, 0xFFFF],
        "the input registers below the write"
    );
    assert_eq!(
        dev.words(4, 6, 2),
        [0, 0x8000],
        "the input registers above the write"
    );

    // Registers and bits are two tables: neither write touched the other.
    assert_eq!(
        dev.bits(2, 3, 11),
        pattern,
        "discrete inputs after the register writes"
    );
}

#[test]
fn the_simulated_device_refuses_a_function_it_does_not_have() {
    let Some(py) = python_or_skip("the_simulated_device_refuses_a_function_it_does_not_have") else {
        return;
    };
    let mut sim = Sim::start(&py, 1);
    let mut dev = sim.connect(0);
    // Read exception status, diagnostics, report server id, read file
    // record, mask write, read/write multiple, FIFO, device identification,
    // 0, and two no device defines.
    let others: [&[u8]; 12] = [
        &[7],
        &[8, 0, 0, 0x12, 0x34],
        &[17],
        &[20, 7, 6, 0, 4, 0, 1, 0, 2],
        &[22, 0, 4, 0, 0xF2, 0, 0x25],
        &[23, 0, 0, 0, 1, 0, 0, 0, 1, 2, 0, 9],
        &[24, 0, 0],
        &[43, 14, 1, 0],
        &[0],
        &[9, 1, 2, 3],
        &[100],
        &[127, 0, 0, 0, 1],
    ];
    for pdu in others {
        assert_eq!(
            dev.ask(pdu),
            [pdu[0] | 0x80, 1],
            "function {} is not one the device has: exception 1, illegal function",
            pdu[0]
        );
    }
    // And it still answers what it does have, on the same connection.
    dev.register(3, 77);
    assert_eq!(dev.words(4, 3, 1), [77], "input register 3 after the refusals");
    assert!(
        !bits_set(&dev.bits(2, 0, 16)),
        "a refused request changed a discrete input"
    );
}

fn bits_set(bits: &[bool]) -> bool {
    bits.iter().any(|b| *b)
}

/// The devices a simulator's `--stats` file names in its newest whole line
/// that `ready` takes, read again until one does or 30 s are up.
fn stats_line(path: &Path, sim: &mut Sim, ready: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let newest = text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .rfind(|line| ready(line));
        if let Some(line) = newest {
            return line;
        }
        if let Some(status) = sim.child.try_wait().unwrap() {
            panic!("sim ended ({status}) with {} holding:\n{text}", path.display());
        }
        assert!(
            Instant::now() < deadline,
            "no such line in {} after 30 s; it holds:\n{text}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_simulator_told_its_port_puts_its_devices_there_and_on_the_ports_after() {
    let Some(py) = python_or_skip("a_simulator_told_its_port_puts_its_devices_there_and_on_the_ports_after")
    else {
        return;
    };
    // Two simulators at once, each on the ports it was told.
    let mut one = Sim::start(&py, 3);
    // The second has a port to spare after its two.
    let spare = free_ports(3) + 2;
    let mut other = Sim::at(&py, spare - 2, 2, &[]);
    assert_ne!(one.port, SIM_PORT, "the test must not sit on the default port");
    let mut devices = [
        one.connect(0),
        one.connect(1),
        one.connect(2),
        other.connect(0),
        other.connect(1),
    ];
    // Five devices, not one behind five ports: a write to each is read
    // back from it alone.
    for writer in 0..devices.len() {
        let value = 0x1100 + u16::try_from(writer).unwrap();
        devices[writer].register(2, value);
        devices[writer].coil(u16::try_from(writer).unwrap(), true);
        for (reader, dev) in devices.iter_mut().enumerate() {
            let written = reader <= writer;
            let want = if written {
                0x1100 + u16::try_from(reader).unwrap()
            } else {
                0
            };
            assert_eq!(
                dev.words(4, 2, 1),
                [want],
                "input register 2 of device {reader} after the write to device {writer}"
            );
            let mut bits = [false; 8];
            if written {
                bits[reader] = true;
            }
            assert_eq!(
                dev.bits(2, 0, 8),
                bits,
                "discrete inputs of device {reader} after the write to device {writer}"
            );
        }
    }
    // And no device more than was asked for: the port after the last,
    // which this test took with the others, is nobody's.
    let past = SocketAddr::from((Ipv4Addr::LOCALHOST, spare));
    assert!(
        TcpStream::connect_timeout(&past, Duration::from_secs(2)).is_err(),
        "a simulator of two devices also listens on {past}"
    );
}

#[test]
fn the_simulators_stats_name_each_device_by_its_port_and_count_what_it_was_asked() {
    let Some(py) =
        python_or_skip("the_simulators_stats_name_each_device_by_its_port_and_count_what_it_was_asked")
    else {
        return;
    };
    let scratch = Scratch::new();
    let stats = scratch.0.join("sim.jsonl");
    let mut sim = Sim::start_with(
        &py,
        2,
        &["--stats", &stats.display().to_string(), "--stats-every", "0.2"],
    );
    let asked = format!("127.0.0.1:{}", sim.port);
    let idle = format!("127.0.0.1:{}", sim.port + 1);
    let mut dev = sim.connect(0);
    // 40 requests of the first device, none of the second.
    for n in 0..20 {
        dev.register(1, n);
        assert_eq!(dev.words(4, 1, 1), [n]);
    }
    let line = stats_line(&stats, &mut sim, |line| line["devices"][&asked]["requests"] == 40);
    let devices = line["devices"].as_object().expect("a line's devices");
    assert_eq!(
        devices.keys().map(String::as_str).collect::<Vec<_>>(),
        [asked.as_str(), idle.as_str()],
        "the devices a line names\n{line:#}"
    );
    assert!(line["t"].is_number(), "a line's time\n{line:#}");
    for (name, connects, requests) in [(&asked, 1, 40), (&idle, 0, 0)] {
        let device = &devices[name.as_str()];
        assert_eq!(device["mode"], "up", "{name}\n{line:#}");
        assert_eq!(device["connects"], connects, "{name}\n{line:#}");
        assert_eq!(device["requests"], requests, "{name}\n{line:#}");
        assert_eq!(device["resent"], 0, "{name}\n{line:#}");
        assert!(device["round_max_ms"].is_number(), "{name}\n{line:#}");
        assert!(
            device["round_mean_ms"].is_number() || device["round_mean_ms"].is_null(),
            "{name}\n{line:#}"
        );
    }
    // The counts are running totals: twenty more make sixty.
    for n in 0..20 {
        dev.register(1, n);
    }
    let later = stats_line(&stats, &mut sim, |line| line["devices"][&asked]["requests"] == 60);
    assert_eq!(later["devices"][&idle]["requests"], 0, "{later:#}");
    assert_eq!(later["devices"][&asked]["connects"], 1, "{later:#}");
}
