# Architecture

Helmsman Factory Automation is a small soft PLC for a factory edge box (a Pi 5
is the reference), headless, with a browser UI. The agent writes Structured
Text modules, an engineer approves them, the box runs them, and the operator
watches them run as a live diagram. This page is the map every roadmap card
points at: what the parts are, which crate owns each, and where the trust
boundaries sit. Product intent lives in `TODO.md` ("Product vision",
"Roadmap M1..M4"); this page is how the code is shaped to deliver it.

Every part below is tagged **built** (on `dev`, tested) or **planned** (a
roadmap card, by id).

## The picture

```
                       ┌──────────────────────────── relay (planned: relay-v0) ─┐
                       │ per-box token · model API key · metering · prompts    │
                       └──────────────▲─────────────────────────────────────────┘
                                      │ HTTPS, box-initiated
 ┌──────────────────────────── the box (Pi 5) ───────┼────────────────────────────┐
 │                                                   │                            │
 │  ┌─ agent loop (built) ───┐   tools   ┌─ box API (built) ───────────────────┐  │
 │  │ draft → check → sim →  ├──────────►│ signals · modules · proposals ·     │◄─┼── canvas in any
 │  │ propose                │           │ snapshots · outputs · audit         │  │   browser on the
 │  └────────────────────────┘           └──┬────────────┬───────────────┬─────┘  │   LAN (built:
 │                                 policy + │ PIN        │ read-only     │        │   canvas-web)
 │                                          ▼            ▼               ▼        │
 │  ┌─ runtime: helmsman-plc (built: N modules, one scheduler thread) ─────────┐  │
 │  │  module A (ST, 10 ms)   module B (ST, 100 ms)   module C (ST, 1 s)       │  │
 │  │     own %I/%Q/%M window, own scan rate, faults stop only itself          │  │
 │  │  ── interpreter + checker: helmsman-iec (built) ─────────────────────────│  │
 │  └───────┬───────────────────────────────┬──────────────────────────┬───────┘  │
 │          │ process image (built)         │ signals by name          │ trace    │
 │          ▼                               ▼ (built)                  ▼ (built)  │
 │  ┌─ CIP adapter ───────────┐   ┌─ I/O map + drivers: helmsman-io ────┐         │
 │  │ helmsman-adapter        │   │ IoMap · Driver · modbus-tcp (built) │         │
 │  │ assembly 150 in, 100 out│   │ WASM drivers (built: wasm-driver)   │         │
 │  └───────▲─────────────────┘   └───────┬──────────────┬──────────────┘         │
 └──────────┼─────────────────────────────┼──────────────┼────────────────────────┘
            │ EtherNet/IP, box is target  │ box is master│ box GPIO (do:N/di:N)
     a scanner (CODESYS,               remote I/O,      stack light, relays
     a Logix PLC, our tests)           drives, sensors

  observed controllers (a CompactLogix): read-only, via helmsman-proto (originator)
  (built: logix-tag driver; no Write Tag, no unrestricted session in the box build)
```

Three directions of traffic, three different rules:

1. **Toward devices the box masters** (remote I/O blocks, drives, its own
   GPIO): the box reads and writes, but only through the I/O map. Logic names
   signals; only the map knows addresses.
2. **Toward controllers the box only observes** (a customer's CompactLogix):
   read-only. The box reads tags, it never writes them.
3. **From a scanner that owns the box** (the box as a CIP adapter on someone
   else's network): the scanner writes the box's input assembly and reads its
   output assembly, as with any adapter.

## Crates

| crate | owns | status |
| --- | --- | --- |
| `helmsman-proto` | CIP originator: encapsulation, CPF, discovery (`ListIdentity`), explicit messaging (`RegisterSession`, `SendRRData`, `Get_Attribute_Single`), Logix tag reads (`logix`: Read Tag, Multiple Service Packet, Read Tag Fragmented, Symbol object browse, backplane routing), Class 1 scanner, the box's one Class 1 I/O endpoint (`endpoint`), EDS reader (`eds`). Byte codecs plus socket-level session, discovery and scanner. Any-service requests sit behind the `unrestricted` feature, the scanner behind `scanner` (which `unrestricted` implies). | built |
| `helmsman-adapter` | CIP target: a sans-IO `Device` state machine (every call takes `now`) and a std-thread server. Identity, assemblies, `Forward_Open`, cyclic I/O on its own I/O endpoint or the box's shared one (`Adapter::start_on`); layouts `opener_sample`, `moxa_e1213` and any EDS (`from_eds`); a simulated E1213 application (`e1213`); misbehaviour knobs for scanner tests; a Logix tag-service fixture (`logix::Controller`) for tests. | built |
| `helmsman-iec` | IEC 61131-3: ST lexer, parser, checker, interpreter; `PLCopen` TC6 XML (LD/FBD/ST) lowered to ST; the standard FB library; the ruSTy differential oracle (dev only). One `Program` scans one `Image` (`%I`, `%Q`, `%M` byte areas) with an instruction budget. | built |
| `helmsman-project` | A project's rules and its `.zip`, no I/O: names, file contents, `Files`, the hand-written ZIP reader/writer. Shared by helmsman-plc's `project` (folders on the box) and the canvas's simulation (projects in browser storage), so an archive moves between them byte for byte. Pure Rust (`miniz_oxide`), wasm-safe. | built |
| `helmsman-sim` | The simulated plant of a project's `plant.sim`, no I/O and no dependencies: devices that answer the program's outputs (heater, tank, motor, valve or cylinder, photo-eye), hand-set ones (button, switch, selector), free-running sources (ramp, exponential, geometric, pulse, step, sine, seeded random walk) and transmitters (4-20 mA, 0-10 V, counts); each input normal, abnormal (stuck, drift, noise, over, under, slow, chatter) or absent. The canvas's `Session` steps it before each scan (`run_plant`). See "Simulated plant". | built: in the page's simulation |
| `helmsman-modbus` | The bytes of Modbus and nothing that moves them: request PDUs (FC 1-6, 0x0F, 0x10, 43/14 Read Device Identification), reply checks (exact lengths, exceptions, echoes, identification objects), the MBAP header. `no_std + alloc`, no dependencies; helmsman-io's TCP and serial clients and the edge node's embassy-net client build their frames here, so one codec is tested once. | built |
| `helmsman-profinet` | PROFINET IO, RT class 1, as bytes and as two state machines without I/O (every call takes `now`): DCP (Identify, Set), the DCE/RPC envelope, the Connect / Write / PrmEnd / application-ready / Release blocks, cyclic frames and their layout, alarms; `controller` (an IO controller for one device) and `device` (a simulated IO device for tests and benches). `no_std + alloc`, no dependencies. | built: against its own simulated device and scapy's dissector; no real device yet (`mdrive-bringup`) |
| `helmsman-iolink` | IO-Link (SDCI) between one master port and one device, as bytes and as two state machines without I/O (every call takes `now`): the M-sequence control octet, the M-sequence types as layouts, the Master message and the Device reply with the 6-bit checksum, Direct Parameter page 1; `master` (one port: the wake-up, the test message at COM3, COM2 and COM1, the page read and its checks, PREOPERATE, the cycle time, OPERATE with cyclic Process Data, a message repeated twice and then the device lost and looked for again; `poll` says what the line does next, so the caller owns the transceiver) and `device` (a simulated device for tests and benches). `pd` reads and writes a value inside Process Data by the bit offset and length an IODD gives it; `iodd` (the `iodd` feature, the one part that allocates, on `helmsman_iec::xml`) reads a device's IODD file for its vendor and device id and the layout of its Process Data by name (records, arrays, simple types, conditional layouts). `Iodd::map_lines` writes that layout as the lines of a node's I/O map (helmsman-nodecore's `iolink`). `no_std`, no allocation and no dependencies without `iodd`. A master of our own for the edge node (Nick, 2026-11-14); the node's `iolink` device line and the P4's transceiver driver follow (TODO.md `iolink-node`). | built: against its own simulated device (startup at each rate, the specification's times, loss and return, a line that drops, cuts, flips and invents octets as a property), the IODD reader against the IO-Link Community's 22 example files (fetched, not committed); no transceiver and no real device yet (`iolink-transceiver`). Not built: ISDUs, Events, the interleaved mode, legacy devices, SIO |
| `helmsman-dhcp` | A DHCP (IPv4) and BOOTP server for the box's own device network, as bytes and a state machine without I/O (every call takes `now`): the message (RFC 2131, options per RFC 2132 and RFC 3396, BOOTP's 300-octet minimum per RFC 1542), a server that keeps one address per Ethernet address (reservations, the address held before, the one asked for, the pool; a running lease is never taken away), the lease file, and `guard` (a probe DISCOVER, and whether a reply came from another server). `no_std + alloc`, no dependencies. The box runs it with `--dhcp IFACE` (helmsman-plc `dhcp`: the sockets tied to that interface, the probe before serving, the lease file in `<state-dir>/dhcp/leases`, `GET /api/dhcp`). | built: against its own tests and property tests, and the box service on loopback; no device yet |
| `helmsman-l2` | Raw Ethernet frames of one EtherType on one interface: a BPF device on macOS, a packet socket on Linux; also an interface's IPv4 address and mask (`ipv4_net`) and a UDP socket tied to one interface (`bind_to_interface`: `IP_BOUND_IF`, `SO_BINDTODEVICE`), for the box's DHCP server. The one crate with `unsafe` (libc calls); everything else forbids it. | built: compiled for both, the BPF path not yet run (needs `/dev/bpf*` access) |
| `helmsman-node` | The edge node's firmware (docs/EDGE.md): `helmsman-iec` without std on an Olimex ESP32-POE2 (esp-hal, the esp toolchain, Xtensa). Not a workspace member (own lock, `make node-build`): the scan bench (Phase 1), then Modbus TCP to a remote block over embassy-net (Phase 2). | built: Phase 1; Phase 2 in progress |
| `helmsman-nodesim` | A stand-in Skipper for a Mac or Linux host (card `node-sim`), a developer tool: the P4 node's API and behaviour on loopback, so browser tests and safety fixes can be checked without the machine. Every request goes through helmsman-nodecore's `Sequence` and its replies are the router's builders, as on both firmwares; the HTTP parser, settings, the program record (two slots, judged by reading both back) and the program-to-map binding (`bind.rs`, compiled from `crates/helmsman-node-p4`) are the firmware's own code; the boot, the scan loop, the runner that carries out each `Step`, the four connections and the check are ported from `node-p4` with their line numbers in the source. A second loopback port (`--control`) arms faults (refuse, refuse after writing, half-written, delay or drop a deploy, check, save, control or module read), holds the store or the next slow step, moves the node's clock, spoils the program slots, sets what each device answers, and reads `/outputs`, `/log` and `/state`. It contacts no device and opens no Modbus port. A normal workspace member (the firmware is not): no `unsafe`, no new dependency. | built: the contract in `crates/helmsman-nodesim/tests` (process-level, over loopback); differences from the firmware are listed in the crate's `main.rs`; no timing fidelity (a host thread, not the P4's executor) |
| `helmsman-plc` | The runtime: a library (`runtime::Runtime`, the multi-module scheduler; `spec`, the `--module` syntax; `store`, snapshots in SQLite) and the binary that puts it behind the adapter. Grows into the box core (scheduler, signals, snapshots, policy, box API) unless a card splits it. | built |
| `helmsman-io` | The I/O layer: `IoMap` (devices, signals, bindings) and its validation, the `Driver` contract, the Modbus TCP driver, the box's channels (in memory until GPIO), a device simulator, the conformance harness, the map file format (`text`), and WASM drivers (`wasm`, the `wasm` feature: drivers compiled to WebAssembly, sandboxed to their device's socket). | built |
| `helmsman-devconf` | Configuration of third-party devices over their own configuration protocols, std only with no dependencies: `moxa_e1200` is the Moxa ioLogik E1200 web console (HTTP client, form and export readers, export / form / set / restart / import / change-password) and `moxa_e1200::sim` (feature `sim`) is a simulated console for tests. A library for now: nothing in the box calls it yet. | built: against its simulator only; the real console was mapped by hand (2026-11-12) |
| `helmsman-diagram` | A module's ST lowered to a read-only FBD-like diagram (`st-graph-view`): nodes, wires, gated regions, each tagged with its `StmtId`; deterministic layout; a trace's values and gates on it; "on because …" as data. Depends only on `helmsman-iec`. | built |
| `helmsman-drawing` | Parts out of a technical drawing, no I/O and no dependencies (wasm-safe): a reader for ASCII DXF (`dxf`: group-code pairs, BLOCKS, INSERT with ATTRIB / ATTDEF, TEXT, MTEXT, LINE, LWPOLYLINE; binary DXF, other entity types and other sections are named in the result, never skipped silently; truncated or malformed input is an error value), the parts a drawing inserts with tag, part number, position, rotation and, for a block with no attributes, the text beside it (`parts`; self-inserting blocks terminate, depth and count are capped), and each part's match to a device-library record as `Matched`, `Ambiguous` or `Unknown` by exact order number or model text (`matching`; takes the library as a slice of `LibraryRecord`, built by the caller from `helmsman_project::devlib`; text beside a part never decides alone). Not wired into the canvas or the box yet (TODO.md `drawing-review`). | built: against a hand-made panel layout and hostile inputs; no vendor DXF yet (`tests/fixtures/README.md`) |
| `helmsman-agent` | The chat panel's agent loop (`agent-loop`): the relay client (protocol v1, and v2 relay-held sessions for harness profiles; HTTP/1.1 on std plus rustls), a bounded SSE reader, assistant-turn assembly from Claude's stream events, the fixed tool set run against the box API, budgets. No dependency on the runtime: its tools are HTTP calls to the box API. Also the playground's local proxy (`examples/playground_proxy.rs`, a dev tool). | built |
| `helmsman-canvas` | The browser app (docs/UI.md), egui, native and wasm: an always-on header row (File / Edit / View menus and the view's actions on the left; the open project, Save, Deploy, the screens, Sign in and the ⋯ menu with proposals and where the program runs on the right) over the Editor (projects, files and program tree, the live diagram with forcing on a box, the ST on demand, I/O / Trend / Claude tabs) or the Monitor (status tiles, phone to wall TV, watch only). Where the program runs is a setting: in a browser the box served, that box's modules over its API; on docs/playground/ (or `?playground`, `?demo`, native) a simulated box in the page, against virtual I/O, with Claude on the visitor's key. | built |
| `helmsman-compat` | The release train's checker (docs/COMPAT.md): the contracts between helmsman, agent-relay, helmsman-devices and helmsman-hardware, checked black-box against a box and a relay built at any ref (a devices checkout served as the library, `agent-relay-local` in front of a stub model, the node firmware's pins against the board's netlist). Run by `scripts/compat.sh` (`make compat`); never on a box. | built: against its own tests and the four repositories at dev and live |

Planned owners, not yet crates: the relay (separate stack, private per
`relay-repo`, in `../agent-relay`: client-agnostic, helmsman is one client). The WASM module host
(`wasm-tier`) is built inside `helmsman-plc` (`wasm.rs`, the `wasm`
feature), below.

## Platforms

CI builds, lints and tests the box (`helmsman-plc` and the crates it needs) on
Linux x86_64 (`gate`), Linux aarch64 and macOS on Apple Silicon (`box (...)`
in ci.yml); those three have a download (docs/INSTALL.md). On Windows x86_64
CI builds and lints the box and does not run its tests (`box builds
(windows-latest)`, since 2026-12-03: the test run failed now and then for
causes nobody had named, and there is no Windows download), so what follows
about Windows is what the code is written to do, not what a run shows.
EtherNet/IP and Modbus TCP are built on all four. Unix-only, so absent or
refused on Windows: raw Ethernet
(`helmsman-l2`, `--dhcp`, PROFINET), the `deploy/` systemd and firstboot
scripts and their tests, and `--time-zone` (it reads `/usr/share/zoneinfo`).
Linux-only: the packet socket and the gpio board. Windows files take the
account's ACL instead of mode bits (0600 / 0700).

## One scan, as built

With a single program (the default deploy) each scan, every `--scan-ms`
(default 10):

1. copy adapter assembly 150 (32 B, written by the scanner) into `%I`;
2. the runtime runs the program once (`Program::scan_at`), under an instruction budget
   (`DEFAULT_BUDGET`, 1 000 000; an endless loop is a `Watchdog` fault, not a
   hang);
3. copy `%Q` into assembly 100 (32 B, read by the scanner);
4. sleep to the next deadline; a late scan skips the periods it missed
   (counted as overruns) rather than bursting.

Each scan's execution time (steps 1 to 3, on a monotonic `Clock` the
runtime reads twice per scan, scripted in tests) and its start lateness
(the tick's `now` minus the deadline it was due at) go into a fixed ring
of the module's newest 1000 scans (`TIMING_WINDOW`; no allocation on the
scan). `Runtime::timing` gives min, mean, max and a nearest-rank p99 of
each and when the module last overran; `/api/modules` serves them as
`timing` (`window`, `exec_us`, `late_us`, `null` before the first scan)
and `stats.last_overrun_ms_ago`, and the Monitor's status tile shows them.

A fault (division by zero, index out of range, watchdog) zeroes that
module's outputs and stops it; the adapter stays on the network so the PLC
can still be found and diagnosed, even once every module has stopped.

## Many modules in one runtime (`multi-module`)

Built in `helmsman-plc` (`runtime.rs`; contract in `tests/runtime.rs`).
On the command line a module is `--module PATH[,name=N][,scan=MS][,i=START+LEN][,q=START+LEN][,m=BYTES]`;
a bare program argument is a module with every default (whole image), so
existing deploys run unchanged. A module can also be a directory
(`--module-dir DIR`, below), which is what the agent writes.

A module is one compiled ST `PROGRAM` plus a schedule and three windows:

- **`%I` window** into the box's input image. Windows may overlap: reading is
  free.
- **`%Q` window** into the box's output image. Windows may **not** overlap:
  two modules driving the same byte is rejected when the runtime is built, the
  same rule `IoMap::validate` applies to signals (`TwoWriters`). Output bytes
  no module owns stay zero.
- **`%M`**, private to the module.

The module is compiled against its windows' sizes and addresses relative to
them, so `%QX0.0` is bit 0 of *its* output window and the checker rejects an
access outside the window at compile time. A module cannot name another
module's memory.

One scheduler thread runs every module whose deadline is due, in a fixed
order, each against a snapshot of its `%I` window taken at the start of its
scan. Its `%Q` window is published to the output image only when its scan
completes. A module that faults has its `%Q` window zeroed and is stopped;
the others keep their schedule. A module whose scan runs past its next
deadline skips the missed periods and counts an overrun, so a slow module
cannot starve the others into a burst. The instruction budget bounds each
scan; the scheduler bounds how often.

## The I/O layer, as built (`helmsman-io`)

- **`Device`**: an endpoint the box is master of: `id`, `driver` name
  (`modbus-tcp`, `modbus-rtu`, `enip-io`, `logix-tag`), `endpoint` (`host:port`, a
  serial port's path for `modbus-rtu`, or an identity the box resolves
  when it connects: `mac=00-90-e8-7e-af-be` through its ARP table,
  `cip=VENDOR:PRODUCT[:SERIAL]` through one `ListIdentity` broadcast,
  `modbus=VENDOR:PRODUCT` through Read Device Identification (FC 43/14)
  to TCP 502 of the hosts its ARP table lists, bounded in hosts,
  concurrency and time (`modbus-identification`);
  `helmsman_io::resolve`, `device-by-identity`), driver params (`unit`,
  `timeout_ms`, and the serial settings).
- **Scan** (`POST /api/devices/discover`, `one-scan`): one request asks
  every protocol the box speaks: the `ListIdentity` sweep, the Modbus
  identification probe (no `?modbus=1` any more; the old switch is
  accepted and ignored) and, in a build with `profinet-io` when the
  running map has a `profinet-io` device naming an interface (`if=`), one
  PROFINET DCP Identify on it. The answer's `found` is one entry per
  device: answers that share a MAC are one device, carrying every
  identity (`identities`: protocol, address, vendor and product fields),
  whether the map binds it and the library's match; an answer without a
  MAC joins the device at its address or stands alone. `protocols` says,
  per protocol, whether it was looked for and why not. `devices` (the
  EtherNet/IP list) and `modbus` stay for one release for the canvas in
  the field. The PROFINET Identify is not run by any test on a wire
  (`resolve::profinet_seen` reads the frames and is tested on built
  ones). The `ListIdentity` to the limited broadcast leaves on the
  default route's interface only, so a sweep to it is asked once from a
  socket bound to each of the host's non-loopback IPv4 addresses
  (`resolve::host_local_addrs`: what `ip -o -4 addr`, else `ifconfig`,
  prints; neither runs, as on Windows: one unbound send, as before), the
  replies gathered over one window and each address listed once
  (`scan-every-interface`). `POST /api/devices/discover?address=A` asks
  the one host `A` (IPv4 only; a multicast, broadcast or unspecified
  address or anything else is a 400): a unicast `ListIdentity` to it and
  the Modbus probe to it, answered in the same shape and not kept as the
  last scan. The Devices tab's Ask row sends it.
- **`Signal`**: what logic names: an identifier, a type (`Bool`, `Int`,
  `Real`), a direction (`In`, `Out`), an optional engineering `unit`
  (metadata, never converted), an optional per-input `poll` period, and a
  **`Binding`**: a point on a device in that driver's own address syntax
  (`coil:0`, `hr:100:f32`), one of the box's own channels (`do:N`,
  `di:N`), or **another module's output** (`Binding::Module`, below). A
  CIP controller's tags and attributes (`logix-tag-read`) arrive as one
  more driver behind `Binding::Device`, with its own point syntax, so
  polling, links and validation apply unchanged.
- **`IoMap::validate`** checks everything that needs no device: unique
  names, identifiers, known devices, parseable points, signal type matches
  point type, outputs only on writable points, one writer per point, units
  of 1..=16 printable ASCII characters, poll periods of 1 ms ..= 60 s and
  only on polled inputs, module outputs as `in` signals naming a valid
  module. It returns every problem, not the first.
- **`Driver`**: `parse(addr)`, `read(&[addr]) -> Vec<Value>` (all or
  nothing, batching is the driver's business), `write(addr, value)`. Strings
  and plain values only, so the same contract crosses a WASM boundary
  unchanged.
- **`modbus`**: the Modbus application layer (points, PDUs, reply checks,
  `app`) over a `Transport`, and the TCP client; the driver is generic over
  the transport. From the spec (citations in `docs/SOURCES.md`).
- **`rtu`**: `modbus-rtu`, the same application layer on a serial line:
  RTU framing and CRC-16, t3.5 silence before each request, the response
  time-out, broadcast (unit 0: writes only, no reply, then the turnaround
  delay), units 1..=247. The receiver hunts for the expected unit and
  function and takes the first frame whose CRC checks, so noise and other
  units' replies are skipped; after a link error the line is drained until
  quiet for a whole time-out, so a late reply is never taken for the next
  answer (RTU has no transaction id; a reply later than about two time-outs
  still could be). CRC errors, truncated frames and time-outs are link
  errors; exceptions are point errors. The serial port is a `Line` trait:
  `rtu::serial` (termios through rustix, the `serial` feature) on the box,
  `rtu::pipe` (in memory) in tests.
- **`sim`**: a Modbus device with cross-wires (a coil driving a discrete
  input, like a wire on the bench), holes in its map (addresses it does
  not have, a request touching one refused whole, as a Universal Robot
  does) and injectable faults, over TCP; and
  `rtu::sim`, the same tables as an RTU unit on a pipe, with the serial
  faults (bad CRC, truncated frame, another unit answering, noise, a reply
  in pieces, late replies).
- **`harness`**: driver conformance, reported as `PASS`/`FAIL`/`SKIP` lines.
  Writes are proven through loops (output wired to input), so a driver that
  only pretends to write fails. Each simulator lists the faults that mean
  something on its transport (a cyclic transport also says how long a
  fault may take to show: `Faults::fault_window`). `cargo run -p
  helmsman-io --example conformance -- --sim` (TCP), `-- --sim-rtu` or
  `-- --sim-e1213` (EtherNet/IP).

- **`enip`**: `enip-io`, an EtherNet/IP adapter (remote I/O) the box
  masters over one Class 1 connection, from a built-in profile
  (`profile=moxa-e1213`), the vendor's EDS (`eds=PATH`, read by
  `helmsman_proto::eds`; `eds=NAME.eds` names the project's own device
  file, a project file kind the Devices tab's Import device… adds and
  `helmsman_plc::driver_dir` resolves to its path when the map loads) or
  explicit points and sizes. Points are bits and
  little-endian words of the input and output assemblies (`di:N`, `do:N`,
  `in:BYTE.BIT`, `out:OFFSET:FMT`, ...); reads answer from the latest T->O
  packet, writes change the O->T image. No T->O data within the
  connection's timeout, T->O of the wrong size, or a refused `Forward_Open`
  is a link error: the driver closes the connection (releasing exclusive
  ownership) and reopens it with the outputs it held from the first packet.
  A point past an assembly or a value its format can't hold is a point
  error. What two more vendors' devices asked of it on the bench
  (2026-11-16, docs/devices/murrelektronik-impact67-e.md and
  novanta-mdrive.md): `config_data=HEX` sends the configuration
  assembly's bytes in every `Forward_Open` (an EDS connection that wants
  configuration gets the EDS's parameter defaults unless the map gives
  its own), for a block that takes its channel setup from the
  controller; a `Forward_Open` refused over a size that is off by
  exactly the run/idle header is tried again with the header the device
  asks for, once the device's own assembly has been read and is as long
  as the connection says (an EDS with the wrong real-time format still
  connects); outputs written since the last packet go out before the
  `Forward_Close`, so the safe values of a box that stops arrive; a
  device that resets the idle TCP session keeps its link, and its
  connection is closed over a new session when the driver goes; O->T
  packets are paced on deadlines. `cargo run --release -p helmsman-io
  --example enip_soak -- HOST --param ... --seconds N` holds a device
  for a while and counts lost links. Behind helmsman-io's `enip` feature, which helmsman-plc's `enip-io`
  feature turns on: in the default build since the real E1213 passed the
  bench (2026-11-02, TODO.md `e1213-bench`). A helmsman-plc built without
  it refuses a box map naming `enip-io` as "not in this build"
  (`helmsman_plc::drivers::not_in_build`); `scripts/lint.sh` lints that
  build so it keeps compiling.
  `enip_sim` (feature `enip-sim`) is a simulated Moxa ioLogik E1213 for
  the harness: `conformance -- --sim-e1213`. The device:
  `docs/devices/moxa-iologik-e1213.md`.
  On a box the links share the box's one Class 1 I/O port with its adapter
  (next item); a device line's `io_port=N` gives a link a socket of its own.

- **`profinet`**: `profinet-io`, a PROFINET IO device the box masters
  as its IO controller (RT class 1). The device line names the station
  and the modules it is built from, as its GSDML lists them (`device axis
  profinet-io mdrive if=en0 slots=0:0x1/1:0x1,1:0x30/1:0x1:i128,...`);
  points are bits and words of the input and output images (every
  submodule's data in `slots` order), big-endian unless the format ends
  in `le`. The state machine is `helmsman_profinet::controller`: find the
  station by name (DCP), give it its address if the line has one, Connect,
  write the parameter records, PrmEnd, wait for "application ready", then
  a frame each way every cycle (8 ms by default) with a watchdog of
  `hold` cycles on both sides. The driver gives it a thread and a `Link`:
  `SimLink` (a simulated device in the process; `if=sim` under the
  `profinet-sim` feature loops its outputs to its inputs) or `raw::RawLink`
  (the `profinet-raw` feature: `helmsman-l2` for the frames, and one UDP
  socket at port 34964 shared by every link of the box, each datagram
  handed to the link that last wrote to its sender). Until cyclic data
  flows a read is a link error whose text is what the startup waits for
  or why the device refused ("slot 2 holds module 0x99"); a submodule
  whose data the device marks bad is a point error. Alarms are
  acknowledged and kept, not yet surfaced. `helmsman-plc`'s `profinet-io`
  feature turns the real interface on; it is not in the default build
  until a device has passed the bench. Not done: GSDML import (the
  `slots=` line is written by hand), record reads, RPC fragmentation (a
  configuration whose Connect exceeds one datagram is refused at load),
  RT classes 2 and 3, the box as a PROFINET device.
  Bench tools: `cargo run -p helmsman-io --features profinet-raw --example
  profinet_scan -- en0` (who is on the wire) and `--example
  profinet_watch -- STATION if=... slots=...` (bring one device up and
  show its inputs); `cargo run -p helmsman-profinet --example
  startup_pcap` writes a whole startup as a pcap for Wireshark.
  `/usr/bin/python3 -I scripts/gsdml-slots.py FILE.xml [--slots 1,5,6]
  [--pdev] [--list]` prints the device line for a vendor's GSDML file
  (ids, the modules in the slots the access point allows, data lengths),
  until the box imports GSDML itself. The edge node runs the same
  controller (docs/EDGE.md "PROFINET on the P4").

- **One Class 1 I/O port per box** (`helmsman_proto::endpoint`). The box
  is a target (scanners send its adapter O->T) and an originator (`enip-io`
  devices send it T->O), and both arrive at UDP 2222. `helmsman-plc` binds
  one `IoEndpoint` on `--bind:--io-port` (2222 by default) and hands it to
  the adapter (`Adapter::start_on`) and to every `enip-io` link
  (`helmsman_io::open_on`). One receive thread routes each datagram by the
  connection ID in its address item. Every ID that arrives is one the box
  chose: for point-to-point the consumer of each direction picks it (the
  target picks O->T, `OpENer` `cipconnectionobject.c`
  `ConnectionObjectGeneralConfiguration`; the originator's T->O ID from the
  `Forward_Open` is what the target produces with, `cipioconnection.c`
  `SendConnectedData`), so the endpoint allocates them for both sides
  (`Router::allocate`; the adapter's `Device` takes its O->T IDs from it)
  and an ID has one owner. Each route is bound to its peer's IP (the
  scanner that opened the adapter connection, the device a link opened), as
  `OpENer`'s `HandleReceivedConnectedData` checks the sender. Unknown IDs,
  the wrong sender and datagrams that don't parse are dropped and counted
  (`IoEndpoint::stats`), never delivered. Each owner (the adapter, each
  link's connection) has its own queue of `QUEUE_LEN` (256); full, it drops
  its oldest datagram (cyclic I/O wants the newest), and one owner's flood
  never touches another's queue. Sends go out through the same socket, so
  devices and scanners see the one port. Closing or timing out a
  connection drops its route. `--io-port` moves the whole endpoint; off
  2222 the links' `Forward_Open` carries a T->O socket-address item (CPF
  0x8001) naming the port, which targets honour (`OpENer`
  `OpenProducingPointToPointConnection` takes its port, else 2222), and the
  box's adapter honours one from its scanners the same way. A real scanner
  that sends to 2222 without one still needs the box on 2222. Tests:
  `helmsman-proto/tests/endpoint.rs` (the router as a property, spoofing,
  overflow), `helmsman-adapter/tests/shared_io.rs` (adapter and originator
  flowing together, churn, a junk flood), `helmsman-plc/tests/bin.rs`
  (`the_adapter_and_an_enip_io_link_share_one_io_port`).

- **`logix`**: `logix-tag`, read-only signals from an observed Logix
  controller by tag name (`in temp real plc Program:Main.Temp@real`); the
  `@TYPE` is the tag's Logix type and is checked on every reply. Reads are
  batched into one Multiple Service Packet per cycle.

- **`local`**: the box's own channels (`do:N`, `di:N`, and
  `i2c:BUS:ADDR:REG[:FMT]` integer inputs from a sensor register) in
  memory, the default. **`board`**: the same channels on the board: a
  `Board` driver over `Gpio` and `I2c` traits (direction rules, formats,
  errors: a line that won't request or a sensor that doesn't answer is a
  point error), and `board::linux` (Linux, the `gpio` feature): GPIO lines
  through the character device's uAPI v2 (gpiocdev) and `/dev/i2c-N` with a
  combined write-then-read (i2cdev). `helmsman-plc --gpio-chip
  /dev/gpiochipN` picks it; the chip is checked at start. Both features are
  in helmsman-plc's `box`, so the canvas's wasm build has neither.
- **`profile`** (`device-profiles`, first slice): a device profile is one
  file per device model (`helmsman-device 1`; vendor, model, kind; the
  transports that reach it, best first, with their settings; channels by
  name with type, unit, safe value and their point on every transport).
  `Profile::map(transport, id, endpoint)` writes the I/O map for one
  transport, a signal per channel (`rio_di_04_count`), and a profile is
  accepted only if every transport's map passes the map's own rules.
  An optional `configure NAME` line (`moxa-e1200` is the only name) says the
  device has a configuration protocol the box speaks; without it the device
  has no configuration routes, and a name the box does not know is a profile
  error naming the line ("Device configuration" below).
  docs/devices/moxa-iologik-e1213.device is the first: it gives the same
  40 signals over EtherNet/IP and Modbus TCP and agrees with the two maps
  written by hand.
  **A map binds channels, the box picks the protocol**
  (`profile_driver`, PROTOCOLS.md step 1): `device rio device:moxa-e1213
  mac=00-90-e8-7e-af-be` names the profile `moxa-e1213.device` (a
  project file kind, `FileKind::Device`, found by
  `helmsman_plc::driver_dir` in the project's folder, else the box's
  driver folder; it must pass `Profile::parse` or the map does not load
  and the problem names the file and line) and `in part_present bool rio
  ch:DI-04` binds a channel. `ProfileDriver` wraps the real drivers: it
  opens the profile's transports in the profile's order, moves to the
  next on a link error before one has worked (the E1213 whose one
  EtherNet/IP connection another controller owns ends on Modbus TCP),
  stays once one works, and starts again from the first after a later
  link loss. `ch:NAME` becomes that transport's point; a point error
  stays a point error; the one-writer rule holds on channels. The line's
  own params are `poll_ms` and `DRIVER.KEY=VALUE` for one transport
  (`modbus-tcp.unit=2`, `enip-io.port=44818`); anything else is refused
  as the profile's business. The transport in use is reported
  (`Driver::transport`, `LinkReport::transport`, `/api/devices`
  `transport`) for a device's details and failure text only: nobody
  chooses it. A changed profile file is a changed driver (its digest is
  part of the link's identity), so it replaces the link at the next
  load.
  **Timing by itself** (step 4): a profile transport may give
  `cycle_ms=A..B`, how fast and how slow the device can be asked over
  it (the E1213's EtherNet/IP: its EDS's RPI range, 100 ms to 3 s). A
  device by its profile with no `poll_ms` polls at the fastest scan
  period of the modules that read or drive its signals (`link::pace`,
  built from the modules at startup and at every reload), held inside
  the preferred transport's limits, and the driver asks a cyclic
  transport for the same rate (`ProfileDriver::pace`: `rpi_ms` on
  `enip-io`, `cycle_ms` on `profinet-io`, a power of two of ms). A typed
  `poll_ms` wins. A link paced differently is another link, replaced at
  the reload. Every link measures its own update period on its
  `cycle_at` clock (the mean of its last `SAMPLES` = 8 good cycles) and
  says **healthy**, **slow** (more than twice the poll asked) or **lost**
  (down, with the driver's sentence); it reports whenever that word or
  the reason changes (`LinkReport`), and `/api/devices` carries `health`,
  `poll_ms` and `measured_ms`. The Devices tab and the Monitor do not
  show the word yet (the canvas is step 3's). Not yet: the canvas's
  add-by-click (step 3), profiles in the device library.
- **`text`**: the map as a file, one `device` / `in` / `out` line each, with
  optional `unit=`, `poll_ms=` (inputs), `safe=` (outputs),
  `wired=VENDOR/MODEL` and, on `int` and `real` signals, the display
  options in any order: `min=X max=Y` (the range), `warn=LO..HI` and
  `alarm=LO..HI` (either side may be empty, not both; low alarm <= low
  warning <= high warning <= high alarm) and `decimals=0..3`. The runtime
  does nothing with the display options: the map keeps them per signal
  (`MapFile::show`, `text::Show`) and `GET /api/signals` serves them as
  `min`, `max`, `lo_warn`, `hi_warn`, `lo_alarm`, `hi_alarm` and
  `decimals` beside `unit`, each `null` when not set, on a box and on a
  Skipper alike (a Skipper's list also gains `unit`); a display colours a
  value past a limit and draws a gauge over min..max. `wired=` names the sensor or actuator
  on a point by its folder in the device library (`in part_present bool
  rio di:3 wired=ifm/if6123`): the runtime does nothing with it, the
  map keeps it per signal (`MapFile::wired`), the agent's `list_devices`
  gives it on the point, and `helmsman_project::devlib` finds the record
  (`Index::by_wired`; a sensor's record has no protocol, an
  `identity.iolink` and its order numbers as `products`, and is never the
  match for a device found on the network). The record is drafted in the
  library from the device's IODD, and its detail is `record.json` in its
  folder (`helmsman_project::devrecord`: what the device is, its on/off
  signals and what their states are called, its wires, its factory
  settings, `draft` until a unit was checked, and which signal the
  switching wire carries only when the library has that from the manual).
  The box serves a record's brief from `GET
  /api/devices/library?wired=VENDOR/MODEL` (and beside a `q=` match), and
  `list_devices` brings it for every wired point as `wired_devices`.
  `list_library_devices` (a box tool, read-only, over MCP; the relay's
  Agent from profile `helmsman/v11`) searches the library by vendor,
  model or the number on a label and gives each match's `wired` value
  and brief, which is what an agent needs to write `wired=` on a line.
  The canvas's Devices and I/O tabs put a line under a wired point
  with the vendor, the model and the kind, the rest in its tooltip
  (`devices.rs`, `WiredBrief`; `wired.rs`, `show_line`; one lookup a
  record): a box answers from `?wired=`, the playground, which has no
  box, reads the library's index and then the record's `record.json`
  itself (`wired::Library`, one fetch at a time, none until a map
  names one). "What is wired here…" on a point opens the picker
  (`wired::Pick`): it searches by the number on the label (a box's
  `?q=`, the playground's `Index::search`), offers only records with
  no protocol, and writes or clears `wired=` on that one line
  (`wired::set_wired`);
  **Assigning a program port to a device channel** is `assign.rs` (plain
  data and text, no egui, unit tests): `place_of`, `free_channels`,
  `channels_for` and `ports_for` read an `iomap::skim` and the program's
  ports (`device_form::ports_of`), `menus` says what each port's menu
  offers and why an item is off, and `assign` / `unassign` rewrite io.map
  line by line (a channel's line takes the port's name, or a channel with
  no line gets the one `device_io::add` writes, placed by
  `device_form::insert_signals`; the port's simulated line goes; the rest
  is byte for byte; going back removes the line as Remove does). `assign_ui.rs` draws
  it: the menu items, `row_menu` for a row of the I/O tab, and the
  question (`DevicesUi::assigning`, `assign_ui`) both views call each
  frame. The Devices tab's point row opens it, or returns
  `DeviceAct::Assign`; the diagram's menu (`diagram_menu.rs`, `Entries::
  assign`, `Viewer::assign`) offers it on a port's Read or Write block,
  and `Viewer::secondary_on_controls` carries
  a right-click made on the switch or force button over a Read block.
  The simulation writes `proj.files["io.map"]` (`assign_act`); a box
  writes the open project's `io.map` buffer, as `wire_in` does;
  `in NAME TYPE module MODULE` is another module's output, `out NAME TYPE
  screen TILE` an output no device takes (the retired floor screen's
  tiles, below). Older maps read unchanged;
  `box`, `module` and `screen` are reserved device ids.

## Signals in the scan (`io-runtime`, built)

`helmsman-plc --io-map FILE` loads the map; a module names signals by
declaring them as its PROGRAM's `VAR_INPUT`s and `VAR_OUTPUT`s (matched by
name, case-insensitively, as ST is). That interface is what a module
manifest declares, and is checked against.

- **`SignalTable`** (`signals.rs`) holds each input's last good read and each
  output's *command*. Outputs start at their safe value.
- **Binding** happens when the runtime is built: an unknown name, a
  `VAR_OUTPUT` on an input signal, a type the port can't carry (integers
  cross as `i64`, so `ULINT`/`LWORD` outputs are refused), and two modules
  driving one signal are all refused before the adapter starts.
- **Links** (`link.rs`), one thread per device plus `box`: each cycle writes
  the commands that changed since the device last took them, then reads
  every input that is due. A link cycles at the fastest of its device's
  `poll_ms` and its inputs' own; an input without one is read at the
  device's rate (a device by its profile with no `poll_ms` is paced by
  its modules: `profile`, above). A link measures its own update period
  and says healthy, slow or lost (`Health`, `LinkReport`).
  A *link* error (I/O, an invalid reply) marks the link down:
  its inputs go missing, and it forgets what the device holds, so every
  output is written again on reconnect. A *point* error (a value the point
  can't hold, a device exception, an unknown tag) stays on that signal: it
  is recorded (`SignalTable::point_error`), a refused output is retried each
  cycle, a refused input goes missing alone, and the link stays up.
- **A module never computes on missing data.** If any signal it reads has no
  value (device down, or a value that doesn't fit the port), it is held: not
  scanned, `%Q` window zeroed, output signals sent to their safe values. It
  runs again once every input is back. An output value its signal can't
  carry (a non-finite `REAL`) faults the module (`OutputRange`).
- **Module outputs as signals** (`signal-model`). `in rate real module
  conveyor` is the `VAR_OUTPUT rate` of module `conveyor`, which other
  modules read as `VAR_INPUT rate`. It has a value only once `conveyor`
  has scanned, and none while it is held or faulted, so its readers are
  held too and their outputs go safe. Nothing polls it, and only
  `conveyor` may drive it. Refused at load: a module reading its own
  output, a reader whose source isn't loaded or doesn't drive the signal,
  and modules reading each other in a loop (which would hold them all
  forever). A reader sees the source's latest completed scan, from the
  same tick if the source comes first in scan order and from the previous
  tick otherwise. An `out` signal is still readable through its command,
  as before.

## Module directories (`module-format`, built)

`helmsman-plc --module-dir DIR` (repeatable, alongside `--module`) loads a
module from a directory: `module.st` and `module.manifest`
(`manifest.rs`; contract in `tests/manifest.rs`). The manifest is a small
line format, hand-parsed like the I/O map:

```text
name     conveyor
author   Nick <nick@example.com>
prompt   Run the belt while start is held; stop on the jam sensor.
scan_ms  50
q        0+2
reads    start jam
drives   motor lamp
param    speed   real 1.5 min=0 max=10 unit=m/s
param    beacon  bool true
```

- **Checked against the program, not trusted.** Every `VAR_INPUT` is
  under `reads` or `param`, every `VAR_OUTPUT` under `drives`, and every
  declared name is a port facing that way (case-insensitive). A manifest
  that disagrees is refused before the adapter starts, so policy and the
  box API can read the manifest instead of the ST.
- **Params are `VAR_INPUT`s bound to a value instead of a signal.** Typed
  (`bool`, `int`, `real`), ranged (`min`/`max`, required for numbers, and
  the whole range must fit the port's ST type), set before every scan. An
  engineer or the agent changes a param by changing the manifest; the
  logic is untouched, and the range is the policy line.
- **Windows** (`i`, `q`, `START+LEN`) are module-relative and only for
  modules that use `%I`/`%Q`; left out, a module has none. `%M` is private.
- `author` and `prompt` (one line each, repeatable) are free text: any
  Unicode except control and invisible formatting characters (no escape
  sequences or bidi overrides in a log or a review). Files over 1 MiB are
  refused.

## WASM modules (`wasm-tier`, built)

A module directory may hold `module.wasm` instead of `module.st`, with
the same manifest (`wasm.rs`, `logic.rs` in `helmsman-plc`; contract in
`tests/wasm.rs`). The runtime holds either as a `Logic` (`St` or `Wasm`),
so scheduling, binding, hold-on-missing, faults, `swap` and `reconfigure`
are the same code for both. Behind the `wasm` feature, which `box`
turns on; the canvas's wasm build never has it.

- **Interface `helmsman/v1`** (versioned by its import module names). A
  module imports `helmsman/v1/in NAME : () -> T` per input,
  `helmsman/v1/out NAME : (T) -> ()` per output, optionally
  `helmsman/v1 now_ms : () -> i64` (the scan's time on the runtime's
  clock, the only clock), and exports `scan : () -> ()`. `T` is `i32`
  (`BOOL`, 0 or 1), `i64` (`LINT`) or `f64` (`LREAL`). Each import is a
  port, named and typed like a `VAR_INPUT`/`VAR_OUTPUT`, so the manifest
  is checked against the imports exactly as against ST (a module whose
  manifest lies is refused before the adapter starts) and ports bind to
  signals by name at load. Any other import (WASI, a memory, a table, a
  global, another function) refuses the module; so do a `start`
  function, f32 ports, a port name that is not an identifier or is used
  twice, and a missing `scan`. No windows: a WASM module's manifest has
  no `i`, `q` or `m`.
- **Runtime: wasmi** (a pure-Rust interpreter; eager translation at
  load, fuel metering, NaN canonicalisation). Chosen over wasmtime for
  the floor of a soft PLC: deterministic fuel per scan without a JIT,
  no executable memory, a small footprint, and the same behaviour on the
  Pi as in CI. Measured (`examples/wasm_bench.rs`, release, M-series
  Mac): a small module's tick 0.16 µs (ST 0.30 µs); a 1 000-pass loop
  16 µs (ST 185 µs); load and instantiate 21 µs. The box binary grows
  about 2.1 MiB (7.9 MB to 10.1 MB, macOS aarch64 release).
- **Limits** (`wasm::Limits`): 1 000 000 fuel per scan (about one unit an
  instruction; out of fuel is a `Watchdog` fault, as ST's budget), linear
  memory capped at 4 MiB (more declared is refused at load, `memory.grow`
  past it returns -1), one memory, one table of at most 10 000 elements.
  Fixed for every module for now (`wasm-limits` asks about per-module
  ones).
- **Faults**: a trap stops the module and sends its outputs safe, as an
  ST fault does; the others keep their schedule. Out-of-bounds memory or
  table access is `IndexOutOfRange`, integer division by zero
  `DivisionByZero`, a `BOOL` output other than 0/1 or a non-finite real
  `OutputRange`, anything else (`unreachable`, overflow, a stack
  overflow in the module) the new `Trap` kind.
- **State**: outputs keep their last value until set again. A swap
  carries outputs and exported mutable globals by name and type; linear
  memory restarts from its data segments. Across kinds (ST to WASM) nothing
  carries. A WASM module is not traced (the tap's request stays open) and
  `Runtime::program` is `None` for it.
- **Stored, proposed and bundled like ST** (`wasm-store`): the snapshot
  store and bundles carry `module.wasm` as a binary blob under its SHA-256
  (a `wasm-module` tree line), a proposal carries it as base64 (`wasm` in
  place of `source`), and the tier comes from the manifest as for ST, which
  is sound because nothing applies until the binary loads and its imports
  match the manifest (`compile_set`). Where the API shows a source it shows
  the module's imports instead (`render::wasm`: interface, size, SHA-256,
  every import's module, name and type); `/api/modules/{name}` keeps the
  ST comment naming size and SHA-256, beside the ports. Over the box API a
  binary is capped by the 1 MiB request body (about 750 KiB of WASM);
  the store and bundles take up to 1 MiB.

## WASM drivers (`wasm-driver`, built)

The `Driver` contract across the same interpreter (wasmi, same version
and features as the module tier), so a driver the agent writes reaches
its own device and nothing else. `helmsman_io::wasm::WasmDriver`, behind
helmsman-io's `wasm` feature (off by default, so the canvas never has
it); the interface is in the module docs of `wasm.rs`.

- **Interface `helmsman-driver/v1`.** The guest exports `memory`,
  `buffer(len) -> ptr` (where the host puts a call's input), `parse`,
  `read` (addresses as `u16` LE length + bytes), `write` (address, a type
  code and the value's 64 bits) and optionally `configure` (the device's
  params as `key=value` lines). It answers through imports: `point`
  (parse), `value` (once per address, in order), `fail` (an error kind
  that maps onto `Error`, a code, a message of up to 256 bytes).
- **One capability**: `send(ptr, len)`, `recv(ptr, len)` (exactly `len`
  bytes) and `close()`, a TCP stream to the device's endpoint from the
  map. No argument names a peer, so there is no other host or port to
  ask for; any other import (WASI, a clock, a memory, a table, a global,
  a `connect`) and a `start` function refuse the guest at load, every
  problem listed (`wasm::check`). `parse` and `configure` get no socket.
  Time-outs are the host's: each socket wait is at most `timeout_ms`, a
  whole call at most that times one more than its addresses.
- **Limits** (`wasm::Limits`): 1 000 000 fuel per call, linear memory
  capped at 1 MiB (declaring more is refused, `memory.grow` past it
  traps), one table of at most 10 000 elements, 64 KiB per `send`/`recv`
  and per call's input, addresses of up to 255 bytes.
- **Faults.** A trap (fuel, the memory cap, a pointer outside its memory
  handed to an import, `unreachable`) or a contract breach (more or fewer
  values than addresses, `parse` answering nothing, a `BOOL` of 2) fails
  the call with `Error::Driver`, a point error: the link reading the
  device marks that point bad (`io-point-errors`) and keeps the others,
  and the runtime carries on. The instance and its connection are
  dropped; the next call starts a fresh one.
- **The first guest**: `crates/helmsman-io/guests/modbus-tcp/`, the
  Modbus/TCP driver ported to `no_std` Rust (same point syntax, PDUs and
  reply checks, no dependencies), 10 KB of WASM. It is not a workspace
  member; `scripts/build-wasm-drivers.sh` rebuilds it for
  `wasm32-unknown-unknown` and the `.wasm` is committed beside it, so the
  tests need no wasm toolchain. It passes the conformance harness the
  native driver passes, and agrees with the native driver, on the same
  simulator and on hostile peers, call for call (property tests in
  `tests/wasm_driver.rs`).
- **Files, named by the map** (`wasm-driver-map`, `wasm-driver-home`:
  "a file path on the box"; `helmsman_plc::driver_dir`, contract in
  `helmsman-plc/tests/driver_map.rs`). A map device line `device ID
  wasm:NAME ENDPOINT ...` runs on the file `drivers/NAME.wasm`, looked
  for in the project first (`<state-dir>/projects/P/drivers/`: the
  project being deployed, else the one `running-project` names), then in
  the box's folder (`<state-dir>/drivers/`, in every mode, a store or
  none). **The first file found is the one**: a project that carries a
  driver runs the bytes it was written and tested with wherever it is
  deployed, the box's folder supplies what a project leaves out, and a
  bad project file is an error, never a fall back to the box's.
  - **Names** are slugs (`helmsman_project::driver_name`: 1..=48 of `a-z
    0-9 _ -`, starting with a letter or digit), so a name is one path
    segment and two never differ by case alone; `wasm:../x`,
    `wasm:Modbus` are refused as "not a driver name" before any file is
    looked for.
  - **Read safely**: regular files only, at most 256 KiB
    (`helmsman_project::MAX_DRIVER`); a symbolic link (the file or a
    `drivers/` folder) is refused, never followed, and on Unix the file
    opened must be the one looked at (device and inode; a rename racing
    the read is read again).
  - **Checked on load** as a driver always was: `wasm::check` and an
    instance started under the default limits without a device
    (`wasm::sandbox`: memory within the cap, segments in bounds,
    `configure` not called), then each point parsed by the guest loaded
    with its device's params (`drivers::Points`, even on a device no
    signal uses). A bad file is a map error naming the device and the
    file (`device rio: wasm:modbus: drivers/modbus.wasm in the box:
    ...`) and nothing loads; a name no file answers is "no such WASM
    driver (no file drivers/NAME.wasm in the project or on the box)".
  - **When a change runs**: files are read when a map loads (at boot,
    and by every apply, rollback or deploy, which reads each file the
    target map names once and loads exactly those bytes), never while
    one runs. A link's identity includes its driver's SHA-256
    (`LinkSet::plan_with`), so a changed file under an unchanged map line
    replaces that device's link at the next load, between scans (outputs
    the new link still has are written by it, as for any changed device;
    the old guest's connection is not carried). A step whose loaded
    driver bytes differ from what the links run on (added, dropped, or
    the file changed) is `output-affecting` (`policy::classify_with`),
    whatever else it changes, so a changed file never rides in on a
    param or logic change; the apply's `reload.drivers` says which bytes
    loaded from where (`{name: {from, sha256}}`). Rollback restores a
    map, not driver bytes: it loads the files as they are then.
  - **The box's folder** is managed by an engineer (the `/api/drivers`
    routes below): uploads are held to the load's check first, then
    written atomically (a temporary file renamed over the old), at most
    64 files; a file the running map loads from the box (no project
    driver in front of it) is not deleted (409).
  - **A project's** `drivers/` travels in its `.zip` as
    `drivers/NAME.wasm` (at most 16, files and drivers together within
    the project's 900 KiB), is copied with it, and is checked as a box
    upload is when an archive is installed (a bad one refuses the whole
    archive). The browser's simulation runs no WASM driver: an archive
    with one is refused there (`helmsman_project::from_zip`).
  - **Not in snapshots or bundles.** A change set holds no driver; a
    bundle carries none (its capability manifest still lists `wasm:NAME`
    under `drivers`, as the map names it) and one an older build wrote
    with a `wasm-driver` line is refused as malformed, saying so. A store
    written when drivers were store blobs (#89, schema 3) still opens:
    a snapshot with `wasm-driver` lines is read without them (their blobs
    still checked; `store::Loaded::ignored_drivers`, logged at boot and
    on every read through the API), and rolling back to one commits that
    content as its own snapshot, recorded as a rollback to the old id
    (`tests/fixtures/store-v3-drivers`).
  - The API shows a driver as interface, size, SHA-256 and problems,
    never the binary. The box ships none built in: the Modbus guest is a
    test fixture (`tests/driver_map.rs` reads the simulator through it
    from a driver file, end to end through the box runtime).

| route | who | body / answer |
| --- | --- | --- |
| `GET /api/drivers` | engineer | `{drivers: [{name, map_name, bytes, sha256, ok, problems}]}` |
| `PUT /api/drivers/{name}` | engineer | the `.wasm` bytes (`application/wasm` or `application/octet-stream`); 201 new, 200 replaced: `{name, ..., replaced, takes_effect}`; 400 name, 413 size, 415 type, 422 `{error, problems}`, 409 a link in its place, 507 full |
| `DELETE /api/drivers/{name}` | engineer | `{deleted}`; 409 while the running map loads it from the box |

- **Not yet**: stream sockets only: a protocol over UDP would need a
  datagram import. Adding a driver to a project is an archive upload (no
  per-file route).

## The trace tap (`trace-tap`, built)

What the live canvas draws: one scan of one module, as it ran. One
exception on screen: a statement that ran, and the arm it ran in, stay
lit for `st_view::HOLD` (300 ms) after the scan they ran in. A frame shows
one scan, so a statement that runs for a single scan (the body of `IF
pulse.Q`) would otherwise brighten for one frame on the frames that land
on it and never on the others: the Blink lamp's flicker.

- **`helmsman_iec::trace`**. `Program::scan_traced` runs a scan and returns
  a `Trace`: per statement (a `StmtId`, with POU, line, column, shape and
  parent arm in the shared `TraceMap`) how many times it started; for each
  IF/CASE the arm taken (last) and per-arm counts; for each loop its
  passes; the fault and the innermost statement running when it struck;
  every scalar of the program at the end of the scan, FB internals
  included (`s.hold.ET`), plus the module image. Statements of FB and
  function bodies count over every instance and call; each instance's state
  is in the values.
- **Cost.** A plain `scan_at` pays one predictable branch per statement
  (about 2% on `examples/trace_bench.rs`); a traced scan about 1% more.
- **`helmsman_plc::TraceTap`** (`Runtime::tap(name)`): sampling on demand.
  A viewer calls `request()`, that module's next scan is traced, the
  `Sample { scan, fault, trace }` lands in a one-slot mailbox that `take()`
  empties. The scheduler thread never waits on it (one atomic load per
  untraced scan; a `try_lock` to post). A UI at 30 Hz traces at most 30
  scans a second however fast the module runs. The tap survives a swap.

## Shift calendar (`shift-calendar`, built)

`helmsman-plc --calendar FILE` loads shifts, breaks and planned downtime
(`calendar/`; file format in `calendar/text.rs`, contract in
`tests/calendar.rs`). Weekly patterns plus dated exceptions (`holiday`,
a dated `shift` that replaces that day's occurrence), in local time at a
fixed UTC offset, with daylight saving written as dated offset changes: no
time zone database (`calendar-timezones` asks about one). Shifts may cross
midnight; overlapping shifts and breaks outside their shift are refused at
load.

- **Evaluation** (`Calendar::at`) is a pure, total function of wall-clock
  seconds: the runtime still has no clock, the binary reads `SystemTime`
  each loop and wakes at least once a second when a calendar is loaded.
- **As signals**: `calendar::Source` adds `in_shift`, `on_break`,
  `planned_down`, `working` (`BOOL`) and `shift_id`, `shift_minute`,
  `shift_left` (`INT`) to the `SignalTable` as box-provided inputs. A
  module asks "in shift?" by declaring `VAR_INPUT in_shift : BOOL;`, the
  same binding as a device signal; a map signal with one of those names is
  refused.
- **Scheduled outputs**: `drive SIGNAL [!]COND` makes the calendar the
  writer of a `bool` output signal. The table records it, and a module
  binding a `VAR_OUTPUT` to that signal is refused at load
  (`TwoWriters`, writer `calendar`). Links write it like any command.
- **Untrusted clock**: before 2024-01-01 (a Pi with no RTC before NTP) the
  calendar's signals are missing, so modules reading them are held, and
  driven outputs go to their safe values.

## Floor screen (`andon-screen`, retired)

The box-driven andon view (a `--screen FILE` layout of tiles, state codes
and colours, served at `GET /api/screen` and drawn by the canvas at
`/?andon`) is retired: the Monitor replaced it and builds its tiles from
the program, not from a layout file (card `andon-layout-after-monitor`).
helmsman-plc refuses `--screen` with that reason, `/api/screen` is a 404,
and the startup line for `/?andon` is gone; `?andon` opens the Monitor.
The code is in git history (`crates/helmsman-plc/src/screen.rs`,
`crates/helmsman-canvas/src/andon.rs`).

What stays: `out NAME TYPE screen TILE` still parses in an I/O map
(helmsman-io's `Binding::Screen`), so an old map loads and reloads
unchanged. Such an output is one no device takes: no link polls or writes
it, a module drives it through a `VAR_OUTPUT` of that name under the
one-writer rule and safe values, and the Monitor shows it as one of the
program's outputs. No layout has to fit it any more.

## Requirement tests (`spec-tests`, built; interview 2026-11-02)

A requirement the engineer and the agent agreed on is kept as a test the
box can run on its own: `test_NAME.st` in the project, a PROGRAM that
drives the program's inputs, steps the clock and checks its outputs with
the `ASSERT` standard block (a Helmsman extension in `library.st`:
`FAILED` latches on the first scan `COND` is FALSE, `FAILED_AT` keeps
when). The runner is `helmsman_iec::spec`, one code path for the page and
the box: the test and the program under test are two compiled `Program`s
scanned in lockstep on one clock at the project's period; each scan the
test runs first, its `VAR_OUTPUT`s are copied into the program's
`VAR_INPUT`s of the same name, the program runs, its `VAR_OUTPUT`s are
copied into the test's `VAR_INPUT`s; `DONE` ends the test. Red: an
`ASSERT` failed (named as words, with its declaration line's comment,
when, and what the test held of the shared ports then, `lamp=FALSE`; a
failure on the first scan says the program had not run yet and what a
test reads is one scan old), either side faulted or does not compile, a
shared port's types differ, `DONE` never came within the limit (two
minutes of simulated time), the test holds no `ASSERT` at all, a declared
`ASSERT` was never called (the block latches `CHECKED` on its first
call), the test shares no port with the program (reads no output, drives
no input), so it could pass whatever the program does, the test declares
a program port in a section that does not connect it (`Misdeclared`: a
program output in the test's `VAR`, a program input in its `VAR_INPUT`;
the verdict says where it goes), or it assigns one program input more
than once at the top level of its body (`DrivenTwice`: a script written
as if statements waited). The structural ones are found before a scan
runs, so the verdict names the cause and not the first `ASSERT` that
happened to fail (2026-11-12: model-written scenarios read an output from
a plain `VAR` and failed "at 0.00 s" three times over). The test's first
comment is the requirement in the engineer's words. Deterministic: no
wall clock, no I/O.

**Untested** (Nick, 2026-11-05). A test file that states its requirement
(a first comment) but declares no `ASSERT`, or whose PROGRAM has an empty
body, is a third state, `Outcome::Untested`: the requirement is written
down and nothing checks it yet. It is neither green nor red: `spec::red`
leaves it out, so it never refuses a deploy or a "Use this code".
`POST /api/projects/{p}/tests` gives each test a `state` (`passed`,
`failed`, `untested`) beside the old fields (`passed` stays true only when
green, so an older client reads an untested one as not passed) and an
`untested` count; `ok` and `red` count only the red ones. A file with no
comment, a body and no `ASSERT` is still red.

**On the command line** (`cli-test-runner`). `helmsman-plc test
PROJECT_DIR [--junit FILE] [--scan-ms MS]` (`project::check::cli`) reads
a project folder with the store's rules (`project::read_folder`, which
`Projects::read` also uses), builds it as a deploy does
(`project::build::build`, for a box started with the defaults) and runs
`project::check::run_tests`, the function the tests route and the deploy
gate call, so CI runs the box's tests. Exit 0 green or untested, 1 a red
test, 2 does not build (each problem `DIR/FILE:LINE:COL`), 64 usage, 74
I/O. A warning (below) is printed on stderr as `DIR/FILE:LINE:COL: warning:
message` and never changes the status; in the report it is the `build`
case's `<system-out>`, and the case still passes. `--junit` writes the
report whole or not at all
(`project::junit`, by hand, no dependency): a `build` case, then one per
test file in name order; red is `<failure>`, untested `<skipped/>`. It
needs `box` (the project rules and the build live there) but opens no
socket. docs/ci/ holds a GitHub Actions template for a project's own
repository.

**Writing a requirement** (`POST /api/projects/{p}/requirements`,
`api::requirements`). *The canvas side of this, the Requirements tab, is
archived since 2026-11-08 (Nick: "not that useful and creates more issues
than it solves"; the scenarios the Agent writes with each change are the
tests) under `crates/helmsman-canvas/archive/requirements/`; the route
stays on the box without a caller.* The Requirements tab was a list of
plain-words requirements; typing one had the agent write the test behind it. The
request is `{text, name?}`: one line (no control characters), 1 to 500
characters trimmed; `name` is snake case (`spec::name_ok`, 1 to 48 of
`a-z 0-9 _`, starting with a letter), else the box slugs the words
(`spec::slug`), unique in the project (`_2` to `_99`). A name whose file
states another requirement is 409; the same words again are the same
requirement and its file. Engineer only, exactly as a file save: an
engineer (or above) login session, as a bearer or the page's cookie with
its same-origin proof; the box token alone is 403. The response streams:

```text
event: requirement  {"name", "text"}
event: text         {"delta"}
event: tool_call    {"id", "name", "input"}
event: tool_result  {"id", "name", "ok", "summary"}
event: retrying     {"error", "after_ms"}
event: test         {"name", "file", "state": "passed"|"failed"|"untested", "why", "revision"}
event: done         {"stop": "end_turn"|"budget"|"refusal"|"offline", "why", "steps", "output_tokens"}
event: error        {"kind", "message", "retryable"}
```

The box asks the relay for the tests profile (`--relay-tests-agent V`,
default `tests-v1`), whose one tool is `submit_test {name, source}`. The
agent loop runs it in process (`Agent::chat_local` with a `Local` runner)
and nothing else: any other name, the box API's tools included, is
answered "not available", unrun. One user message: fixed words outside
the envelope, then the requirement, the name and the project's built
program files (no tests, no `vN.st` iterations) inside `<box-data>`. On
`submit_test` the box checks the name is the one it gave and that the
source declares exactly one PROGRAM, `test_NAME`; writes the requirement
as the first line (`spec::header`, every `(*` and `*)` in the words
broken with a space so nothing escapes the comment); and runs it with the
spec runner against the project. A test that does not compile or checks
nothing (no `ASSERT`) is answered with why and nothing is written; the
model may resubmit while its budget lasts (8 turns, 2 calls a turn, 64k
output tokens, 5 min). One that compiles is saved as a normal project save
(version-checked, a revision by the session's person, audited), passed
or failed (a failing test is a correct test of a program that does not
meet it yet). Offline, with no relay, or when the agent wrote nothing,
the requirement is written down untested (`spec::placeholder`: the
comment and an empty `PROGRAM test_NAME END_PROGRAM`) unless its file is
already there, and `done` says `stop: "offline"` when the agent was not
reached. `test` comes once, after the agent's events and before `done`
or `error`: the file as it now is on the box, run.

Test files never deploy: the project build (`project::build`) and the
page's build both skip `spec::is_test` files. The page runs the tests
after every build change and before Deploy and "Use this code" (a block
answer is tested with the candidate file in place); a box runs them when a
project opens, after each save (`POST /api/projects/{p}/tests`, token or
session, nothing changes) and inside the deploy's approval path
(`projects::red_tests`).

**A red test warns and refuses nothing** (Nick, 2026-11-15: "just do
automated testing and don't let random requirements get in the way of the
flow"; before that a red test refused Deploy and "Use this code", 409 on
a box). The page deploys and names the red tests after what runs, in the
note and as a warning in Messages. A box deploys, lists them in the
answer's `red` (one line a test, empty when none) and in the audit
detail of the approval and of the apply (`deployed with N requirement
test(s) red: ...`). `helmsman-plc test` keeps its exit status 1 for a red
test: a project's own CI still fails on one.
The Requirements tab of the right panel (archived 2026-11-08) showed one row per test, green or
red with why.

The Describe tab is one path in the page and on a box (`agent-instruct`,
crates/helmsman-canvas/src/instruct.rs; Nick 2026-11-05: no chat). The
engineer types an instruction; the request carries the whole file in its
scope (`scope::Scope::envelope`), the program and its errors, and the
history of that file, read back from the project's History
(`instruct::history` over the revisions' Agent pages,
`<earlier_instructions>`): every change to the file, oldest first, each
its instruction with its reason and its result on lines under it (Nick,
2026-11-23, `history-in-context`; until then the last five instructions
alone). It is cut to `HISTORY_TOKENS` (64 000, estimated at a third of
the characters, `instruct::tokens`) by `instruct::fit`: the newest whole,
and one line saying how many older ones are not shown. On the page the history is read from the project's **history log**, not
from its revisions (`SimProjects::log`): the browser keeps twenty
revisions, and what was asked of a file must outlive the version that
did it. The log is the project's `agent.md` (`helmsman_project::agent`,
which was the old conversation file: saved and zipped with the project,
in no revision, never an edit), one page per change holding its
instruction, file, reason and result (`instruct::log_entry`), written by
`save_as` whenever a revision carries an Agent page; a project from
before the log reads the pages of the revisions it still has. A log
page that opens `Summary for: FILE` / `Covers: N` stands for everything
before it on that file. It is written by the relay's `summary` agent
(`helmsman/summary-v1`): when a file's history is past `HISTORY_TOKENS`,
or the log is three quarters of `agent::MAX_PAGES` full, the page asks
it beside the instruction, on a third link (`ask_summary`,
`instruct::compaction`: the oldest changes, as many as leave the rest at
half the budget, with the summary that already stands), and the answer
takes the place of the entries it covers (`instruct::summarised`,
`SimProjects::log_summarise`). The instruction under way went with what
fits; the summary is for the next one, and a relay that does not serve
the agent is not asked. A box still reads its revisions' pages (it keeps
200) and asks for no summary.
A change's own History record says how many
earlier changes went with it, not which. A box keeps every Agent page of
the open project it has read (`box_projects::PAGES`, as many as the box
keeps revisions), where it kept the newest ten. The answer is a `Why:` line, the whole file in
one ```` ```st ```` block and ```` ```st scenario ```` blocks
(requirement tests in the same format). It is checked before anything is
written (`verify::check`): the code taken into a copy through
`scope::apply`, the scenarios added, compiled, the scenarios run with
the project's own tests, and the whole-file rule (`verify::full_copy`: no
elision markers, every POU with its header and END_ line, the landed file
equal to the code). Three more rules keep a scenario honest: when the
answer changes what the file does, a scenario must fail on the file as it
was (`verify::indistinct`); a scenario marked `replaces test_X` stands only
when X is red with the new code, and the outcome keeps both wordings
(`verify::contradicted`, `Check::replaced`); a block that never closes
means the answer was cut off and is red. A stop for `max_tokens` (page) or
`budget` (box) is a failed run, never a complete answer. The file goes
once: when the program is that one file, `<current_program>` points at the
`text:` in `<edit_scope>`. On a box the check runs at the image sizes and
scan period the box reports for the project (`tests` in `GET
/api/projects/{p}`), and an instruction ends if another project is opened
before its answer is in. A failure goes back with what failed, up to two
retries (`verify::next`). After them only an answer that cannot be taken
is refused (`Check::blocked`: cut off, outside its scope, not the whole
file, code that does not compile): nothing is written and the tab says
why. What the tests say (`Check::warnings`: a scenario that failed, a
requirement test the code turns red, scenarios that pass on the old file
too) refuses nothing: the file is written, the status counts the checks
that did not pass and Messages lists them as a warning; a scenario that
failed is not kept as a test. Green is written into the file at once and saved as one revision
whose Agent page is `instruct::record` (instruction, reason, scenarios,
failed attempts, the Agent's words), the scenarios kept as test files;
Undo restores the revision before it. The tab shows only the instruction
box, Send or Stop, Undo, and a status line with the reason.

An answer without code is one reason and the nearest things to click
(`describe-offers`, Nick 2026-11-23, `offers.rs`: "I can't do this one"
is no answer where the program is edited by describing). The prose may
end in at most two `Offer:` lines. `Offer: rename <old> <new>` is the
page's to carry out, since an answer may change one file and a name is in
io.map, every `.st` and the tests: it is planned when the answer comes in
(`offers::kept`, over `device_form::rename_plan`; one that cannot be done
is not shown), planned again on the click, written into every file and
saved as one revision with its Agent page (`Instruct::rename_record`),
so Undo and History treat it as a described change (`take_offer` in
both views; on a box through `save_agent`). `Offer: instead <instruction>`
is sent as the engineer's own. The reason shows in the tab's ink
(`Tone::Note`), not as a warning. The rule is in each prompt that can
reach the tab: `claude::SYSTEM`, `instruct::BOX_RULES`, and the relay's
playground profile from `playground-v9`; an older profile sends none
and the tab shows its words as before.

"Chat about this" (`chat-about-this`, Nick 2026-11-16, `chat_about.rs`)
makes the diagram something to point at. A right click on a block has the
item, on the page and on a box; an input's or output's row will call
`chat_about_signal(name, chrome)` on either view. Choosing it sends
nothing: it opens the Describe tab and adds a chip to `Instruct::chips`,
drawn above the instruction box (`instruct::chips_ui`: wrapped by hand
and cut to the column, an x on each, at most eight, none twice). A chip
holds the name, kind, file:line, the statement (cut at 40 lines or 2000
characters) and the named blocks wired to and from it, traced through the
operators between (`chat_about::of_node`, `of_signal`; names spelled as
the files spell them). When the instruction is sent the chips go with it as
one `<chat_about>` envelope after `<requirement_tests>`
(`chat_about::envelope`, defanged with the other envelopes, which now
include `chat_about`), stay in the retries of that instruction, and are
then empty.

What the Agent's last change did is marked on the diagram
(`Viewer::agent_change`, against the baseline the host keeps): the blocks
it added are outlined green, and the ones it removed are red. A removed
block whose old place is free on the diagram drawn now is a ghost there,
with the old wires between two such ghosts. One whose old place is under
a block drawn now would lie half over it, a little off, so it is a small
red tag over that block's top right corner instead (`st_view::hosts`,
`draw_ghosts`; Nick, 2026-11-17): `was = 1` on a block the change added
(what took its place), `removed = 1` on any other, two names at most and
a count of the rest.

Selecting blocks (Nick, 2026-11-16, `ui_tests/multi_select.rs`) is the
other way to point. `Viewer` keeps a selection beside `pick`: blocks of
the diagram (a fold drawn as one block selects all it holds), cleared with
`pick` on a new scope or a fold change and gone with the viewer when the
source changes. A primary drag that starts on empty space (not on a block,
a region's label or an input pin) draws a rubber band; on release the
blocks it touches replace the selection, or join it with Shift or
Ctrl/Cmd held. Shift or Ctrl/Cmd and a click toggles a block and does not
pick it; a plain click on a block picks it and makes it the whole
selection, and a plain click on empty space or Esc clears it (Nick,
2026-11-17). So does a click anywhere off the diagram
(`app::clicked_off_the_diagram`, after the frame is drawn), except in the
Describe tab and on its tab button, where the selection is being used: its
chips, and the instruction typed about it. Only a released click changes
the selection: a press that becomes a drag (a block moved, the view
moved, a band) leaves it as it was, and while a band is being drawn the
blocks it touches so far are drawn selected (`Viewer::selected_live`).
The proposal review's diagram has the same gestures (`review_view::select`:
click, band, Shift or Ctrl, Esc, a click off, the middle button or Space
to move the view), kept with the widget's state; nothing reads its
selection yet. Esc is left alone while a menu or
popup, a note, a modal or a field with focus has it (`Viewer::menu_open`,
set by the host, plus egui's own state at this and the last frame, since
panels drawn before the diagram let go of their focus first). The view no
longer pans by dragging empty space: a middle-button drag, or any drag
with Space held, does, and the arrow keys as before (the wheel zooms; W A S
D panned until 2026-11-26). The selection is the Agent's focus: each frame the host makes
`Instruct::focus` (`chat_about::focus_of`, kept while the selection, the
collected chips and the diagram text are what it was made for) one chip
per selected statement, none that is collected already, as many as
`MAX_CHIPS` leaves after the collected ones, with `more` counting the
statements left out. They are drawn after the collected chips in the
selection's blue, their x deselects (`Focus::off`, taken by
`chat_about::apply_off`), and an instruction carries them in the same
envelope, which says how many more are selected and not included. The
selection stays through the send. Selecting changes no tab and sends
nothing.

A block's lines are placed through the project's `locate`
only while the diagram is of the deployed text; on a box, through the
build's `(* file *)` headers when that project is the one running, else
the one program file that is the running source.

The transports differ. In the page, `claude.rs` sends it to the Messages
API with the playground's system prompt, the failed answers of the same
instruction as earlier turns. On a box, `box_agent.rs` sends it as one
`POST /api/chat` message, the answer format (`instruct::BOX_RULES`) in
front because the relay profile's prompt is the box's own, in a new
conversation per instruction (a retry continues it); the change is saved
through `PUT .../files/{f}` with `page`, and Undo is the box's restore.
A proposal the box's agent stores instead is offered for review and
nothing is written.

On the free chat the page asks for less and uses the wait (`agent-edits-not-files`,
`agent-wait-questions`, 2026-11-15). The relay's status says what a turn's
body may carry beside its messages (`claude::Takes`: `"thinking"`,
`"agents"`), and the page sends nothing a relay did not list, so an older
relay is asked as before.

- **The lines that change.** Where the relay serves the `edits` agent, the
  `<edit_scope>` asks for ```` ```st edit ```` blocks (the lines as they
  are, a line of `=======`, the lines as they are to be) and
  `edits::expand` puts them into the file before anything else looks: every
  check above runs on the whole file it makes, so the rules are the same
  either way. A block applies only where its lines stand in the file
  exactly once (white space at a line's end aside, then indentation
  aside); otherwise the answer is refused in words the Agent can act on. A
  long file is then no reason to plan in steps (`steps::big_ask`). An
  agent that sends a whole file is still taken.
- **One question.** With the instruction, the relay's `ask` agent gets the
  instruction and the program on a second link (`claude::Side`) and
  answers in about a second with at most one question and two or three
  answers, or nothing (`ask::parse`). It shows as a card under the
  instruction box. A click before the Agent has written anything sends
  the instruction again with the answer in it (`Instruct::resend`). A
  later click waits: once the change has passed its checks it is held
  while the relay's `check` agent says whether it does what was picked
  (`ask::verdict`), for at most `ask::CHECK_PATIENCE` seconds. A change
  that differs goes back to the Agent once, as a failed check does
  (`Instruct::amend`); if that correction never passes, the change that
  did is written. The question and the answer go on the change's History
  page; they make no test of their own. Not on a box yet.

Asking without extended thinking was measured and left out: the agent
ladder's `HELMSMAN_LADDER_QUICK=all` says why (`agent_ladder_tests.rs`).

## Simulated plant (`helmsman-sim`, built in the page)

A project's `plant.sim` (`helmsman_project::PLANT`, never built or
deployed) lists the machine's devices, one a line, `KIND NAME key=value`
(`text.rs`; each kind's keys, roles and defaults in `Kind::keys`, which
the popup reads too), and a `mode INPUT WORD [VALUE]` line for each input
that is not normal. `Plant::step(dt_ms, read)` runs once a scan before
the program reads its inputs (`Session::run_plant`, ahead of `feed`):
`read` gives the outputs the last scan left and the panel's values of
hand-set inputs, every device moves on by the scan on its own millisecond
clock (a `slow` input's device by a fraction of it), sensors read the
devices after them, and each input it drives comes back through its mode
as a `Feed`. `Session` puts the value into the input as its type holds it
(rounded, held inside an integer's range; TIME in seconds) and the `ok`
into `NAME_ok` when the program has that input.

- **Physics.** A heater is a first-order lag solved exactly per step
  (the step size does not move where it gets); a tank integrates its net
  rate inside 0..max; a motor and a valve slew linearly at their ramp and
  travel; an eye counts belt time. Sources are functions of their clock,
  but the walk, which steps at its interval with the seeded generator.
- **Modes.** Stuck holds the value given or the one it had; drift adds
  rate × time since it began; noise adds a seeded uniform ± size; over
  and under go a tenth of the span past the input's range
  (`Plant::range`); chatter randomises a BOOL for its time after each
  change; absent gives no value and `ok` FALSE. As on a box (`Link::run`
  marks a lost device's inputs missing, `runtime::set_inputs` then holds
  the module, outputs safe), an absent input holds the program
  (`Session::held`, `spec::Scanned::hold`: no scan, outputs zero) unless
  the program declares the BOOL input `X_ok`; then it runs on, `X` at its
  last value. On the box `X_OK` binds to no signal of its own
  (`signals::bind`, `PortBinding::ok`): it reads whether `X` has a value,
  and a watched `X` gone missing no longer holds the module
  (`signals::watched`).
- **Seeded.** `seed N` (1 by default) fixes the noise, chatter and walk:
  a run is the same run every time, so a requirement test of a fault is
  deterministic.
- **Requirement tests** run against it too (`helmsman_sim::iec`): the
  runner (`spec::run_with`) calls a `spec::Machine` each scan after the
  test has driven its inputs and before the program runs; `TestPlant`
  steps the plant and sets the inputs it drives. Every input starts
  normal; a test sets a mode with outputs named after the input
  (`X_absent`, `X_stuck` / `X_stuck_at`, `X_over`, `X_under`,
  `X_drift`, `X_noise`, `X_slow`, `X_chatter`, found on the first
  scan). A test-driven input stays the test's while normal; faulted, the
  plant takes it from the test's value. The page (`verify`,
  `playground_view::run_tests`) and the box (`project::check`, the
  requirements API) run the same machine, so a test means the same in
  both.
- **Edits** carry: a device of the same name and kind keeps its state,
  the clock runs on (`Plant::carried`); a cold restart starts the plant
  over. A line it cannot take, and a port the program has no variable
  for, are warnings on `plant.sim` in the page's diagnostics.

## Sim replay (`sim-replay`, built)

The evidence an engineer approves an output change on: what a proposed
module would have done over the last few minutes, beside what the running
one did. `record.rs` and `replay.rs` in `helmsman-plc`; contract in
`tests/replay.rs`.

- **Recorder** (`record::Recorder`). Just before each tick the scheduler
  calls `observe(now, &table)`: every signal a module reads that the
  runtime does not compute (device and box inputs, the calendar's
  signals, outputs the calendar drives) is compared with the last tick
  and each change, value or missing, stamped with the tick's `now`. So
  the recording is exactly what the modules scanned against, on the
  runtime's clock; the links are untouched. Module outputs are not
  recorded: replay recomputes them.
- **Bounded**: `RecordConfig { window, max_bytes }` (default 10 min,
  4 MiB, about 100 000 changes), allocated up front, never grown.
  Evicted changes fold into a per-signal base value, so a recording is
  exact from its `start` however much was evicted.
- **Never blocks the scan**: the ring is behind a mutex the scheduler
  only `try_lock`s; changes it cannot hand over wait in a preallocated
  backlog (part of the same byte budget). A reader that holds the ring
  past the backlog restarts the recording from the scheduler's view:
  history is lost, never falsified. Measured
  (`examples/record_bench.rs`, release, M-series Mac): `observe` costs
  about 65 ns with 16 signals, 190 ns with 64, 700 ns with 256 when
  nothing changed (2.4 µs when all 256 did), against a 10 ms scan; a
  snapshot of a full 4 MiB ring holds it about 0.35 ms.
- **Recording** (`record::Recording`): channels, base values at
  `start`, changes to `end`. Exported as versioned text
  (`helmsman-recording 1`, one `signal` / `base` / `at` line each,
  reals in shortest round-trip form so it reads back bit for bit),
  hand-parsed, 64 MiB cap, every problem reported with its line. This
  is what a proposal carries and what tests use as fixtures.
- **Replay** (`replay::replay(table, i_len, q_len, modules, &rec)`):
  a fresh `Runtime` (programs cold-restarted) over a copy of the table,
  fed the recorded values and ticked at its own deadlines from `start`
  to `end`. It *is* the live runtime, so hold-on-missing, faults and
  scan periods behave as live. Refused: a recorded signal whose type or
  role the map changed (`Changed`), a module reading a signal the
  recording lacks (`NotRecorded`), modules that don't fit (`Config`),
  over 5 000 000 scans (`TooLong`).
- **Output**: a `Timeline`: per driven signal a `Track` (the value after
  each tick at which it changed: a step function, plus `rises()` and
  `on_time()`), per module its `Running` / `Held` / `Faulted` spans, and
  each fault with its time. `propose(.., running, proposal, &rec)`
  replays the running set and the set with the proposal swapped in (or
  added) and `compare`s them per signal: `extra_rises()` is "would have
  fired 3 more times".
- **Faithfulness**: replaying the running modules over a recording taken
  from the runtime's start reproduces the live outputs exactly when live
  scans were on time (property-tested against the Modbus simulator over
  TCP); a late live scan saw a slightly later `now`. A rolling window
  starts timers and counters cold at its `start`. The CIP scanner's `%I`
  image is not recorded and replays as zero. A proposal faster than every
  running module sees data at the running tick rate
  (`replay-granularity` asks).

## Trends on the box (`box-trend-source`, built)

The Editor's trend on a box opens with the last minutes of each pinned
signal, then streams (`api/trend.rs`, contract in `tests/trend.rs` and the
`api.rs` and canvas `box_projects_tests.rs` tests; the canvas side is
`box_trend.rs`).

- **Not the recorder.** It keeps only what modules read, never their
  outputs, and a pinned lamp is an output. Instead a ring per tracked
  signal, fed from the views the scan thread publishes (the values
  stream's source; the API's accept loop samples the newest one every
  stream period, so the scan never waits): a point when the value
  changes, on the scheduler's clock.
- **Bounds.** 10 min a signal (the value the window opens on kept), 2400
  changes a signal, 64 signals at once (one more is refused, never
  swapped for another's): about 7 MiB worst case. At most 16 signals a
  request (400 past that); names the box has no signal for come back
  `unknown` and are never tracked.
- **Who pins.** Signed in, the person's pins (an account; a role-PIN
  session pins for its role) are kept by the box: `GET /api/trends/pins`
  and `PUT /api/trends/pins {signals}` (a login session; the box token is
  no one, 400), at most 16, 256 people, in the state directory's
  `trend-pins` file (written whole on each change, read at boot under the
  same bounds; a bad file starts with no pins) so they survive a restart,
  while history stays in memory and starts over (card
  `trend-pins-persist`). Signed out, the browser keeps them
  (`localStorage`, wrapped). `GET /api/trends?signals=a,b` (a session,
  like every read) answers `{now_ms, window_ms, signals: [{name, points: [[t_ms,
  value]]}], unknown, refused}` and keeps those signals tracked for a day
  after the last ask; the page asks on open, on every pin change and every
  10 min. A person's pins stay tracked while pinned.
- **The tab** draws up to six pins as steps over the box's window,
  extended by each values event (`at_ms`), the last value held to now.

## The desk (`desk-on-box`, built)

What a person had in front of them on the box's page (the open project
and file, unsaved edits with the box version each was made against, the
Agent's input, the screen, the sign-in name, never
a password or PIN): `crates/helmsman-canvas/src/desk.rs` keeps it in the
browser (`localStorage`, at most 1 MiB, written at most once a second when
it changed) and, signed in, on the box per person (`OnBox`), so it follows
the person between screens.

- **On the box** (`api/desk.rs`): `GET /api/desk` answers the session's
  own desk (`{owner, desk}`, `desk` null when there is none; 401 signed
  out) and `PUT /api/desk` sets it (a login session; the box token is no
  one, 400). The owner is the session's, as for the trend pins (an
  account, or the role for a role-PIN session); neither route takes one
  from the request. The body is read into the desk's own fields and
  written back from them, so anything else in it is dropped. At most
  512 KiB (413 past it), 64 people (507 for a new one past that, rather
  than dropping someone's unsaved work); every PUT is audited. Kept in
  the state directory's `desks/` (0700, one file per owner named by the
  owner in hex, written atomically, read under the same bound).
- **Newer wins.** The desk carries `saved_at`, when its work (the edits
  and the inputs) last changed, never moving back. On sign-in the page
  asks for the box's desk before sending any, and takes it when it is
  newer than its own (the project opens again with its file and edits,
  as after a reload); otherwise its own goes to the box. The box refuses
  a desk older than the one it holds (409), and the page then reads the
  newer one. A role change on the same account keeps the desk; signed
  out, or with the box not answering, the browser's is the desk.
- **Taking a newer desk never drops an unsaved edit.** The edits are
  merged per file: one edited here stays as it is here (for a file edited
  on both screens this page's text stays, and saving it is refused as
  stale if the box's copy moved), and the other screen's other edits come
  in. With an unsaved edit in the open project the page stays on that
  project and file; typed inputs, a conversation and a half-filled form
  stay too. A different person signing in on the same page (the desk
  names its owner in this browser) starts the page empty and asks for
  their desk; an answer for the person before is dropped by its `owner`.
- **A desk this page cannot read in full.** Each field is read on its own,
  so a newer page's conversation does not take the edits down. A browser
  slot that did not read in full is left as it is until the person
  changes something, and a box desk that is not a desk at all is not
  fought over: the browser keeps it and the page says so.
- **The Agent's conversation and the device form** (`desk-agent-and-forms`).
  The desk also keeps the Describe tab's turns with the box's agent and the
  last instruction's outcome (`desk::Conversation`), and a half-filled New
  device form with its points (`devices::NewDevice`; the EDS by its file
  name in the project, never its bytes). The conversation is capped at
  128 KiB of the desk: the newest turns first, each with at most 16 KiB of
  answer, 2 KiB of message and 40 rows (proposals first), and an Undo only
  while its file is at most 64 KiB. The form keeps 256 rows and 256
  characters a field, and any setting whose key names a credential
  (`desk::is_secret_key`: a password, PIN, token, key or secret) is left
  out. Both count as work, so a change dates the desk. Past the box's
  512 KiB the conversation goes first, then the form, then the biggest
  edits. After a
  reload an instruction that was under way is over with nothing written,
  and the proposals its turn stored are still linked; a proposal decided
  since (no longer a draft in the Proposals list) shows as decided and is
  not offered again. The box reads both into their own shape like the rest
  of the desk, so any other field is dropped.

## Snapshots (`snapshots`, built)

`helmsman_plc::store` (`store.rs`; contract in `tests/store.rs`) keeps
every applied change set in one SQLite file, `DIR/snapshots.db`;
`helmsman-plc --store DIR` runs whatever head is (and takes no other
module, map or calendar source).

- **A change set is files, byte for byte**: each module's
  `module.manifest` and its program, `module.st` or `module.wasm` (params
  live in the manifest), the I/O map (the bindings) and the calendar. Commit checks that each manifest
  parses and names its module and that the map parses; it does not compile
  (whoever applies compiles first).
- **Content-addressed**: blobs are keyed by SHA-256; a snapshot's id is the
  SHA-256 of a canonical text tree (`helmsman-snapshot 1`, then one
  `module NAME MANIFEST SOURCE` or `wasm-module NAME MANIFEST WASM` line
  per module by name, `io-map H`, `calendar H`). Same content, same id, in
  any store; an ST snapshot's id is what it was before WASM modules. Blobs
  are bytes; the tree says which are text, and one read as text that is not
  UTF-8 is an error. Every read re-hashes
  the tree and each blob, so a corrupted or edited row is an error, never
  wrong content. A tree plus its blobs is what a bundle carries (below).
- **History is an append-only log**: one entry per apply or rollback, with
  author, prompt, approver and time (caller's clock), each hashed over its
  fields and the previous entry's hash, so edited history fails `list`.
  Rollback is a new entry pointing at old content. Committing what head
  already is writes nothing. `diff(a, b)` names modules added, removed or
  changed (source, manifest, which params), devices and signal bindings
  changed, and whether the calendar changed.
- **Guarded**: triggers refuse `UPDATE` and `DELETE` on every table; the
  file carries an application id and `user_version` (schema 3), and a
  newer schema is refused rather than misread. Schema 2 is schema 1's
  tables plus `wasm-module` lines: a schema 1 store opens as it is and is
  marked 2 by the first commit holding a WASM module, so an older build
  keeps opening it until then and is told to upgrade after
  (`tests/fixtures/store-v1` is a store from before). Schema 3 added
  `wasm-driver NAME H` lines (drivers as store blobs, #89); this build
  writes none and reads them as "WASM drivers" says (the driver left out
  and logged). Writers take SQLite's write
  lock up front (`BEGIN IMMEDIATE`, WAL), so concurrent commits never lose
  an entry. Author and approver are one line, prompt may span lines; none
  may carry controls or invisible formatting characters (as the manifest).

## Hot swap (`hot-swap`, built)

`Runtime::swap(module, &mut table)` replaces the module of the same name
between its scans (contract in `tests/swap.rs`). The adapter, the links and
the other modules never notice.

- **Checked like a fresh load**, by the same code, against the other modules
  as they run: windows, sizes, period, ports against the `SignalTable`, one
  writer per `%Q` byte and per output signal. A refused swap changes nothing.
- **State carries by name and type** (`Program::state` / `Program::restore`
  in `helmsman-iec`): top-level `VAR`, `VAR_INPUT`, `VAR_OUTPUT`, not
  `VAR_TEMP`, constants or located variables. A variable carries whole when
  its type has the same shape in both programs (same elementary type; same
  enumeration; same array bounds; same struct or function block, by name and
  members), so a `TON` keeps its elapsed time and a `CTU` its count; a new or
  retyped variable starts at its initial value. Every copied slot is also
  checked against the new slot's type, so nothing ill-typed lands in memory.
  `%M` keeps its bytes over the length both share.
- **No glitch**: the `%Q` bytes and output signals the module keeps hold their
  last values until the new program's first scan; bytes it gives up go to
  zero and signals it stops driving go safe at once.
- A **faulted or held** module restarts Running, its state carried; a faulted
  one is next due on its old phase after the last tick (open question
  `hot-swap-faulted-state`).

In the binary, an approved change reaches the runtime as
`Runtime::reconfigure` (the whole module set in one step: modules kept are
carried as `swap` carries one, new ones start cold, ones dropped have their
bytes zeroed and signals made safe), run by the scan thread between ticks;
see the approval policy below.

## RETAIN across a restart (`retain-persist`, built)

A deploy carries every variable; a restart of the box (reboot, power cut,
killed process) keeps the ones a program declares in a `VAR RETAIN`
block, and only those (`NON_RETAIN` and plain `VAR` start at their initial
values). Contract in `crates/helmsman-iec/tests/retain.rs` and
`crates/helmsman-plc/tests/retain.rs`; code in `helmsman-iec`'s `state.rs`
(`Program::retain_state`, `State::encode`/`decode`,
`Program::restore_retain`) and `helmsman-plc`'s `retain.rs` (`box`).

- **The checker warns where RETAIN is not kept**: inside a
  `FUNCTION_BLOCK` (declare the instance RETAIN in the program instead) or
  a `FUNCTION`, on `VAR_TEMP` or a located variable. A warning
  (`Program::warnings`, the checker's first non-blocking diagnostic; the
  box logs it at start and lists it with the project check, see **Warnings**
below) never stops the program, since such code compiled
  when RETAIN was ignored and older projects must still open. Errors only
  for what was never valid: RETAIN with `NON_RETAIN` or `CONSTANT`, and
  past `MAX_RETAIN` (65 536) values per program. Nothing is kept in part.
- **On disk**: `<state-dir>/retain/<module>.ret`, magic `HRT1`, length,
  CRC-32 and the encoded state (each variable's name, type shape and
  values). Written through a temporary file, synced, renamed, folder
  synced.
- **Rate**: the scan thread never writes. At most once a second it hands
  the modules' RETAIN values to a writer thread through a latest-wins slot
  it only `try_lock`s; the writer writes a module only when its values
  changed. A power cut loses at most the last second. A module a deploy
  removes, or one with no RETAIN left, has its file removed.
- **Planned stop**: SIGTERM and SIGINT (`signal-hook`, `flag` only, behind
  `box`) set a flag the scan loop checks once per scan; it then makes an
  unthrottled offer (`Writer::offer_now`), waits up to 5 s for the writer
  (`Writer::flush`), prints `SIGTERM: RETAIN values written, exiting` and
  exits 0, so a planned stop keeps every RETAIN value. The snapshot store
  writes on deploy, not periodically, so it needs no last write.
  `HELMSMAN_EXIT_WITH_STDIN` (tests) still exits at once, unflushed.
- **At start** each ST module's file is restored by name and type, the
  rules a deploy carries by; stderr names what was restored, what starts
  fresh because its type changed or it is new, and what was dropped. A
  damaged or oversize (over 8 MiB) file is reported, moved aside to
  `.ret.damaged`, and the module starts cold.
- A cold restart from the API resets RETAIN too (IEC 61131-3's cold
  restart). Not yet: RETAIN inside a function block type, and `%M`
  retention.

## Strings (`st-string`, built)

`STRING[n]` (1 to 255 characters; a bare `STRING` is `STRING[80]`) is part
of the language inside a program: variables of every section (including
struct members, array elements, function block members, `VAR_GLOBAL` and
function results), single-quoted literals with the `$` escapes (`$$ $' $L
$N $P $R $T`, `$HH` for any byte), assignment, the six comparisons, `LEN`,
`LEFT`, `RIGHT`, `MID`, `CONCAT` (two or more), `FIND`, `INSERT`,
`DELETE`, `REPLACE`, and `X_TO_STRING` / `TO_STRING` / `STRING_TO_X` for the
numeric types and BOOL. `WSTRING` is refused with a diagnostic. Code in
`helmsman-iec`'s `strs.rs` (the functions), `lexer.rs` (literals), `check.rs`
(types, scratch sizing) and `interp.rs`.

- **Storage.** A string does not make `Value` bigger or non-`Copy`. It is a
  fixed region of the same slot array as everything else: `ceil((n+1)/16)`
  slots, each holding 16 bytes (a `Value::Int`), the first byte the length,
  the rest the characters, everything past the length zero. So a struct or
  array copy, a by-value argument, a function block instance and a hot swap
  carry strings with no special case, and two equal strings are equal slot
  for slot. (The first design put the bytes in a separate store beside the
  slots; packing them into slots was chosen because every existing move
  already copies slots.)
- **Expressions.** A string-valued expression (a call, a conversion) is
  evaluated into a scratch region sized at check time from its worst case,
  after the program's frames in `mem_init`. Scratch is 64 KiB at most per
  program: more is a compile error, not a run-time fault. Nothing in the
  scan path allocates: the functions work in stack buffers of 255 bytes.
- **Truncation, not faults.** Assigning, passing by value and returning cut
  the text at the destination's declared length (ruSTy does the same:
  oracle `strings_agree_with_rusty`). A position or count outside the string
  selects nothing or everything to the end; `FIND` answers 0 when there is
  no match. Text that is no number converts to 0, FALSE or 0.0; spaces
  around it are ignored and a fraction or exponent is cut toward zero for
  an integer type, as ruSTy reads it (the oracle test pins each form).
  Comparison is by byte value, a prefix sorting first.
- **Budget.** String work charges the instruction budget by bytes handled, so
  a loop of `CONCAT`s ends in `Fault::Watchdog`.
- **Characters.** One byte each. The lexer refuses a literal with a
  character outside printable ASCII (write other bytes as `$HH`), invalid
  UTF-8, an unterminated literal, a bad escape, or more than 255 bytes.
- **Not signals yet (card `st-string-signals`).** A STRING port works inside
  its program but `Program::ports()` skips it, so it is no box signal, not
  in `/api/signals`, the values stream, trends, OPC UA, or bound to I/O or a
  test's shared ports; `RETAIN` on a string is a compile error that names the
  card. `Program::get_str` / `set_str` and the trace's text accessor read
  and write one by path; `Program::get` does not return it.
- **Typed asserts.** `ASSERT_EQ_BOOL`, `_INT` (any integer type, as LINT),
  `_REAL` (any real, as LREAL, with a `TOLERANCE` input; a NaN fails),
  `_TIME` and `_STRING` in library.st keep ASSERT's outputs and latch what
  the first failure saw (`GOT`, `WANT`, `WHAT` from the `MESSAGE` input).
  `spec.rs` turns that into `c failed at 3.20 s: speed was 40, expected
  50 (...)`; a plain `ASSERT`'s text is unchanged. A test can compare text
  it builds itself, but cannot read a program's STRING output until the
  signals card shares STRING ports.

## Dates and times of day (`st-tod-date`, built)

`DATE`, `TOD` (`TIME_OF_DAY`) and `DT` (`DATE_AND_TIME`) are elementary
types of the language, in `helmsman-iec`'s `dt.rs` (calendar arithmetic,
text), `lexer.rs` (literals), `check.rs` (types, arithmetic, the functions)
and `interp.rs`. The `L` forms (`LDATE`, `LTOD`, `LDT`) are refused with a
diagnostic, as is `LTIME`.

- **Representation.** Three more `Ty` variants, held as `Value::Int` like
  `TIME`: signed 64-bit nanoseconds, so `Value` is unchanged and stays
  `Copy`. `DATE` and `DT` count from 1970-01-01T00:00:00 (proleptic
  Gregorian, no time zone, no leap seconds), `DATE` at midnight; `TOD`
  counts from midnight and stays in `0..86_400_000_000_000`. That is
  ruSTy's representation, which the oracle can then compare as plain
  numbers. The cost is the range: 1677-09-21 to 2262-04-11 for a `DT`
  (a literal outside it is a compile error), and a resolution of
  nanoseconds nobody asked for. Zero is 1970-01-01 and midnight. They
  are not numbers: no implicit or explicit conversion to or from an
  integer, real or `TIME`, no `-x`, `*`, `/`, `MOD`.
- **Literals.** `D#2024-02-29`, `TOD#22:00:00[.fraction]` (up to 9
  digits), `DT#2024-02-29-22:00:00[.fraction]`, and the long prefixes
  `DATE#`, `TIME_OF_DAY#`, `DATE_AND_TIME#`. Refused with the reason: a
  day that does not exist (29 Feb of 1900 or 2023), hour 24, second 60,
  a missing part, a fraction past nanoseconds, a value beyond the range,
  more than 40 characters of body.
- **Comparison** (`= <> < > <= >=`) between two values of one type;
  `MIN`, `MAX`, `LIMIT`, `SEL`, `MUX` work too.
- **Arithmetic** is ruSTy's table and nothing else: `TOD +/- TIME` (wraps
  at midnight), `DT +/- TIME`, `DATE - DATE`, `TOD - TOD` and `DT - DT`
  (each a `TIME`, not wrapped). Overflow of a `DT` wraps like `TIME`
  does. Everything else (`DATE + TIME`, `TIME + TOD`, `TOD + TOD`) is a
  diagnostic that lists what is defined; a `TOD` from a `TIME` is
  `TOD#00:00:00 + t`.
- **Functions.** `DT_TO_DATE`, `DT_TO_TOD` (and the long
  `DATE_AND_TIME_TO_DATE`, `DATE_AND_TIME_TO_TIME_OF_DAY`, `TO_DATE`,
  `TO_TOD` on a DT), `DATE_TO_DT` (midnight), `CONCAT_DATE_TOD`,
  `CONCAT_DATE(y, m, d)`, `CONCAT_TOD(h, m, s, ms)` (0, the epoch or
  midnight, when there is no such date or time, as ruSTy), `DAY_OF_WEEK`
  (0 Sunday), and `DT_NOW()`. Not built: the `SPLIT_*` functions (outputs
  by reference), the `L` forms.
- **Text.** `TO_STRING`, `DATE_TO_STRING`, `TOD_TO_STRING`, `DT_TO_STRING`
  print the literal (`D#2024-02-29`, `TOD#08:30:00.5`, with the fraction
  only when there is one), and `STRING_TO_DATE` / `_TOD` / `_DT` read it
  back (prefix optional, spaces around ignored; anything else is the zero
  value, like text that is no number). The print form is Helmsman's, not
  a clause: it is the literal itself, so it round-trips.
- **The clock.** `scan_at`'s clock is time since the program started, not a
  date. `Program::set_wall_clock(ns)` gives the DT at that clock's zero;
  `DT_NOW()` is that plus the clock, so the host owns the time zone (the
  program has none) and a reset or hot swap keeps it. Unset it counts from
  1970-01-01. An initial value cannot call it.
- **The box's clock** (`helmsman-plc`'s `zone.rs`, `Runtime::set_wall_clock`;
  contract in `tests/zone.rs`). `DT_NOW()` reads the box's own time zone:
  the system's, from the TZif file `/etc/localtime` points at, read once at
  start, or `--time-zone NAME` (an IANA name from the OS database, or
  `UTC`). No dependency reads it: `zone.rs` parses TZif (RFC 8536: the
  transitions, then the POSIX rule of the footer for later years) and
  checks the name before it is a path (no `..`, no absolute path, 64
  characters, no empty or dotted part). The system zone falling back to
  UTC says so in the journal; an explicit `--time-zone` that cannot be had
  stops the box. The runtime re-reads the system clock on every tick, adds
  the zone's offset for that instant and hands the result to every module
  it is about to scan, so a long-running box never drifts, a step of the
  system clock or a daylight-saving change shows at the next scan, and any
  way a program gets installed (load, swap, reconfigure, rebind, restart)
  has the clock without its own code. Local time is not monotonic: at the
  end of daylight saving `DT_NOW()` repeats an hour and at its start skips
  one. Replay and requirement tests run on their own scan clock and keep
  counting from 1970. The canvas's simulation (`playground.rs`,
  `host_local_ns`) takes the browser's local time when the clock starts
  over (a new program, a restart), keeps it across a deploy, and runs at
  the simulation's pace from there.
- **Not signals.** A DATE, TOD or DT port works inside its program but
  `Program::ports()` skips it, like a STRING one: not in `/api/signals`,
  the values stream, trends or OPC UA. `RETAIN` works (the state encoding
  has the types). The diagram's live value of a whole DATE, TOD or DT
  variable reads as its literal (`TOD#23:00:00`), not as nanoseconds.

## Box API (`box-api`, built)

`helmsman-plc --api ADDR` (default `127.0.0.1:8080`, `0.0.0.0:8080` for the
LAN, `off`): one HTTP/1.1 + JSON surface for the canvas, the agent's tools
and MCP (`POST /mcp`, below) (`api/`; contract in `tests/api.rs`). Endpoints are listed at
`GET /api` and in `api/mod.rs`.

- **HTTPS (`box-https`, built; `api/tls.rs`, contract in
  `tests/https.rs`).** On by default (`--https on|off`; a build without
  the `https` feature is plain HTTP). At first start the box makes a
  P-256 key with `ring` and a self-signed X.509 v3 certificate for it,
  written in `api/tls.rs` rather than by a crate (rcgen is not in the
  lockfile, and a few hundred bytes of DER do not need one): `CN=helmsman-plc`, valid to
  9999-12-31, CA false, serverAuth, names `localhost`, the host's name,
  `127.0.0.1` and `::1`. Cert and key are one PEM file, `tls.pem` (mode
  0600) in the state directory, made once (atomically: starts racing
  settle on one) and then only read, so the fingerprint stays across
  restarts and upgrades. A file that does not hold a matching cert and
  key stops the box rather than being replaced: a new certificate means
  every browser trusting it again, so it is the operator's call (delete
  the file). The SHA-256 fingerprint (as browsers and `openssl x509
  -fingerprint -sha256` print it) goes to the journal at every start and
  is at `GET /api/policy` as `transport.fingerprint`, which the canvas
  shows in its ⋯ menu. The person compares it once with what the
  browser shows, then trusts the certificate. rustls (ring, TLS 1.2 and
  1.3, ALPN `http/1.1`) serves it on the API's own port: the first byte
  of a connection decides. A TLS handshake (`0x16`) is TLS. Plain HTTP
  from this host (loopback, or the box's own address: scripts, the
  agent's own calls, `curl` in the deploy script, an SSH tunnel) is
  served as before. Plain HTTP from anywhere else is never served: a
  `GET`/`HEAD` is redirected (301) to `https://` on the Host it asked
  for, anything else is 403. A client mid-handshake gets nothing back,
  not even an error, and every connection stays under the request
  deadline whatever it sends; at the worker cap a box with HTTPS drops
  the connection instead of a plain 503. Relative URLs and the
  `EventSource` streams follow the page's scheme, so the canvas needs
  nothing.

- **Reads** (`GET`) need a session like everything else, since card
  `read-lock` (Nick, 2026-11-08, `secure-defaults`): before it a box bound
  to the LAN showed its programs, the I/O map, live values, the audit log
  and the snapshots to whoever reached the socket. The reads: signals with
  live values, quality and point errors, modules (source, manifest, ports,
  status, stats), a module's latest trace (a `GET` requests the next
  traced scan; 202 until one lands), output commands and safe values,
  device links, the EtherNet/IP adapter (`GET /api/adapter`:
  `{protocol, bind, on}`, `bind` the address its listener really holds,
  absent when it is off; the Devices tab names it under the tree and says
  nothing for an older box's 404), proposals, the audit log, and snapshots (`--store`:
  history, a snapshot's files, a diff). Two event streams (SSE: one-way
  is all the canvas needs, and it is plain HTTP, so the same bounded
  parser serves it): live values and status, and a module's traces. What
  answers without a session: the canvas's own files (the page has to load
  to sign in), `GET /api` (the route list), `GET /api/health` (`{up,
  build}`, nothing else, for a monitor to poll), `GET /api/login`
  (`{credentials}`: `pins`, `accounts`, `unavailable` or `none`, so the
  sign-in form knows what to ask before there is a session) and `GET
  /api/site` (what the beacons already tell the whole LAN; the site view
  reads it across origins). `GET /api/session` answers 401 itself. A read without a
  credential is 401 before any routing, so nothing can be probed, and it
  is logged but never audited. The canvas asks the person to sign in on
  the first 401 and reads nothing until they do; the EtherNet/IP adapter
  stays on at boot (being an adapter to another PLC is the job, and it
  never writes to other controllers), and OPC UA stays loopback-only,
  anonymous, read-only. The box's own agent, MCP and the test runner send
  the box token on their reads, as they did on their writes.
- **Everything else** needs `Authorization: Bearer <token>` (64 hex
  digits, made on first start in `api-token`, mode 0600, under
  `--state-dir` or systemd's `StateDirectory=`, else `helmsman-state` in
  the working directory, printed once to the journal), or a login session
  from `POST /api/login` (below). The working-directory default is for a
  bench run: its token and certificate stay beside where it was started,
  not in one per-user folder every checkout and test copy would share.
  Tests pass `--state-dir` or run the binary from a directory of their
  own; `tests/bin.rs` fails if one leaves `helmsman-state` in the crate. A token,
  password, PIN or session in a query string is refused on any request.
  Every authenticated call is appended to the audit log whatever its
  outcome, with the snapshot id it concerns and, for an account's
  session, the person.
- **Browser sessions (`canvas-token`, built).** The box token is for
  machines (scripts, the agent, MCP); the browser never holds it.
  `POST /api/login` takes `{user, password}` on a box with accounts, or
  `{role, pin}` on a box without (the role's PIN through the same gate
  apply uses: lockout, 1 KiB cap, constant-time check; refused, and
  counted toward nothing, once an accounts file exists), JSON only (415
  otherwise: a cross-site form cannot send it). A login carrying
  `X-Helmsman-Request: 1` and a same-origin proof (below) is the
  canvas's: the session comes back only as `Set-Cookie:
  helmsman_session=<64 hex>; HttpOnly; SameSite=Strict; Path=/api;
  Max-Age=43200` (3600 for a role-PIN session), never in the body, so no script on the page can read
  it; a login over a live cookie ends that session first (rotation).
  Without the header the session comes back as `token` in the body, for
  `Authorization: Bearer`, as before. The server keeps only the token's
  SHA-256, in the accounts session table (an account's: 12 h, 12 h idle; a role PIN's: 1 h, 15 min idle; 8 per
  account or per role, 256 per box); a role-PIN session is the role's
  (audited with the role and no person; history says `ROLE (PIN)`) and
  ends at its next use once an accounts file appears. Over the box's
  HTTPS (below) the cookie is also `Secure`; over plain HTTP (this host
  only, or a box run with `--https off`) it is not.
  `GET /api/session` says who the cookie (or a bearer session) is, so a
  reloaded page knows; `POST /api/logout` ends it on the box and sends
  `Max-Age=0`; any 401 on a cookie also clears it.
- **CSRF.** A request authenticated by the cookie (any method but `GET`:
  a read changes nothing, the cookie is `SameSite=Strict`, and the
  canvas's `EventSource` streams cannot send a header, so a `GET` takes
  the cookie alone) must carry exactly one `X-Helmsman-Request: 1` (a
  cross-site form cannot send a custom header; a cross-site `fetch` with
  one needs a preflight the box never answers) and an `Origin` equal to
  the scheme the request came over (`https://` over TLS, `http://`
  otherwise) + its `Host`, or, with no `Origin`, a `Referer` on that
  origin; anything else (missing or wrong header, another site's or an
  opaque `null` origin, two origins, a look-alike `http://box.evil/`
  referer, a form post) is 403 before the session is looked up, so a
  forgery neither uses nor refreshes it, and is only logged. The
  canvas's `fetch` sets `referrerPolicy: same-origin` on its own calls:
  under the pages' `Referrer-Policy: no-referrer` a browser would send
  `Origin: null` even to the same origin.
- **Precedence.** An `Authorization` header, when sent, is the
  credential and the cookie is not read: a wrong token is 401 whatever
  cookie rides along, and a bearer is never held to the cookie's
  same-origin rule (no other site can make a browser send one). `/mcp`
  takes the box token only (and sits outside the cookie's path). A
  cookie the box did not issue (made up, the box token, one character
  off, two `helmsman_session` cookies at once) is 401.
- **No write path.** There is no route that writes a signal, an output, a
  param or a module. `POST /api/proposals` stores a checked draft (a module
  directory's two files, or one param's value): parsed, compiled against its
  windows, held to its manifest, its signals checked against the box, and,
  when the box runs a change set, carrying the change set applying it would
  commit, its snapshot id, its diff, its tier and a preview of what it
  does to the running values (`state`: which keep, which reset because
  they are new or their type changed, which are dropped; `api/carry.rs`,
  worked out once at creation by restoring freshly compiled target
  programs from freshly compiled running ones, never from the scan
  thread's state). An apply answers, and audits, the carry the swap
  actually made (`Runtime::last_carry`). The only way a draft runs
  is `apply`, the only way back `rollback`, both through the approval
  policy (below). A project deploy (`projects`, below) is an apply of
  the project's build, through the same path, by an engineer's session.
- **The scan never waits on it.** The scheduler publishes a view (signal
  values, module status and stats, `%Q`) every 100 ms on a fixed grid
  with a `try_lock`, retried on the next scan if a reader holds the slot; the API reads only
  that, the catalog fixed at startup, the trace taps, and the snapshot
  store (its own SQLite connection, on API threads only). While the API
  runs the scan loop wakes at least every 100 ms to publish.
- **Bounded.** Hand-rolled on `std::net` (no new crates; `serde_json`, already
  in the workspace, for JSON): one request per connection unless the client sends
  `Connection: keep-alive` (then up to 100, 10 s idle; waiting connections do not
  count toward the cap, but at most as many as the cap wait, so up to twice
  the cap in threads, and one that sends its next request is not checked again), 32 at once (503
  beyond), 8 event streams, 16 KiB head, 64 headers, 1 MiB body,
  `Content-Length` only, 5 s for the whole request however slowly it
  arrives, 2 s for any write before a client is dropped, 10 min for an
  event stream (the browser reconnects). Audit log and
  proposals are bounded and refuse (507) rather than forget. A browser
  watching the box holds two event streams, so the 8-stream cap is four
  screens at once.
- **The canvas** (`--ui DIR`, `api/ui.rs`; contract in `tests/ui.rs`):
  `GET /` and the files beside it are the wasm canvas `make canvas-web`
  builds, on the API's origin (no CORS). Only `GET`; a path is refused
  (404) before the file system is asked unless every segment is
  `[A-Za-z0-9._-]`, not empty, not dot-led (after percent-decoding, so
  `%2e%2e`, `%2f`, `%5c`, `%00` and any non-ASCII never pass), at most 8
  segments of 128 bytes, with a served extension (html, js, wasm, css,
  json, svg, png, ico, woff2, txt); what passes must resolve to exactly
  itself (no symlink below the directory, no case-folded match) and be a
  regular file of at most 64 MiB. Files stream in 64 KiB chunks within the
  write timeout per chunk and 120 s per file. Trunk's content-hashed names
  are cached a year (`immutable`), everything else revalidates
  (`no-cache`); HTML carries a CSP of `'self'`, `'wasm-unsafe-eval'` and its
  own inline scripts by SHA-256.
- **Build match** (`build-match`): the box and the canvas are built
  separately, so both carry a stamp, `HELMSMAN_BUILD`, baked in by
  `crates/build_stamp.rs` (the build scripts of helmsman-plc and
  helmsman-canvas `include!` it; helmsman-canvas's build script then
  rasterizes the glyph library, `assets/glyphs/*.svg`, into alpha masks
  with resvg, a build dependency that never reaches the wasm graph;
  `glyph_lib` tints them when it draws, docs/UI.md "Glyph library"):
  `git describe --always --abbrev=9`,
  `HELMSMAN_BUILD` from the environment if set, "unknown" without either.
  Every reply, files and event streams too, carries the box's as
  `X-Helmsman-Build`; the canvas reads it off its fetches (the device poll
  every 5 s, so a box restarted on a new build is heard within that) and
  shows a banner under the header when the two are known and differ
  (`stamp::differs`; "unknown" on either side is no mismatch).

## Approval policy (`approval-policy`, built)

The safety story as code: `helmsman_plc::policy` (tiers, policy file, PINs)
and `api/approve.rs` (the apply path); contracts in `tests/policy.rs` and
`tests/approval.rs`.

- **Tiers, from the diff alone** (`policy::classify(running, target)`):
  `param` when only param values changed, each within the range the
  *running* manifest declares (the manifest may be re-rendered, the program
  byte for byte the same); `logic` when programs or manifests changed but
  every module drives the same signals and `%Q` bytes, the map is the same,
  and the calendar's `drive` lines are the same; `output-affecting` for
  anything else that can move an output: the I/O map changed at all
  (bindings, devices, safe values), the WASM driver bytes the map loads
  added, dropped or changed (its file; it is what reaches a device), a module's `drives` or `%Q` window
  changed, a module that drives something was added or removed, the
  calendar's `drive` lines changed, or a manifest or calendar does not
  parse. When in doubt, up. What a proposal says about itself is never
  read. Property-tested against an independent "what can drive an output"
  oracle: nothing that alters it is ever below output-affecting.
- **Policy, with a floor in code.** Per tier, the least role whose PIN
  applies it and whether a sim replay must be attached. The floor:
  `param` operator, no replay (applies live; undo is one rollback);
  `logic` engineer + replay (the preview); `output-affecting` engineer +
  replay; at most 5 wrong PINs before a lockout of at least 30 s that
  doubles per further wrong PIN up to 1 h. `--policy FILE` (`helmsman-policy
  1`, one `TIER ROLE replay=yes|no` line per tier, `lockout N SECONDS`,
  `min-replay SECONDS`, hand-parsed) can only be stricter: a file that
  loosens anything, or asks less of a higher tier than a lower one, stops
  the box at startup naming the line. `GET /api/policy` serves it.
- **Roles and PINs.** operator < engineer < integrator, each with its own
  PIN, set with `helmsman-plc --set-pin ROLE` (PIN on stdin) into `pins`
  in the state directory (mode 0600, refused if readable by others):
  PBKDF2-HMAC-SHA256, 600 000 iterations, 16-byte random salt each, over
  the `sha2` the store already uses (HMAC and PBKDF2 written out and
  checked against RFC 4231 / RFC 7914 vectors; no new crate). One lockout
  for the whole box across roles and connections; checks are serialized,
  so parallel guessing is no faster. While locked no PIN is checked
  (429, `Retry-After`). A PIN is only ever in a request body: never logged,
  audited or echoed (malformed bodies get a fixed message, not serde's).
  A PIN past 1 KiB is wrong without being hashed as typed (PBKDF2
  rehashes a long key every iteration).
- **Accounts replace PINs (`local-accounts`, built).** `policy/account.rs`,
  `api/login.rs`; contracts in `tests/accounts.rs`. `accounts` in the
  state directory (`helmsman-accounts 1`, mode 0600, refused if others may
  read it, hand-parsed): one `USER ROLE enabled|disabled pbkdf2-sha256
  ITERATIONS SALT HASH` line per person, the PIN file's hash and
  iteration floor. `helmsman-plc account add USER ROLE | passwd USER |
  disable USER | enable USER | list` edits it, passwords on stdin only.
  **Once the file exists the box refuses every role PIN** (403, even a
  right one) and approvals come from a login session; without it, PINs
  work exactly as before. The file is read again on every login and every
  use of a session, so disabling an account, changing its password or
  role, or removing the file ends its sessions at their next use, without
  a restart; a file that will not load stops the box at startup, and one
  that breaks while it runs refuses every login, session and PIN (503).
  `POST /api/login {user, password}` (no token) answers a session token:
  32 random bytes, kept server-side only as their SHA-256, ending 12 h
  after login, after 12 h unused (a role-PIN session: 1 h and 15 min), on `POST /api/logout`, or when the
  account changes; at most 8 per account (a further login ends the
  oldest) and 256 per box. A wrong password counts toward a lockout of
  that account (the policy's `lockout`, doubling to 1 h) and toward a
  box-wide one (4 times the allowance within an hour, any accounts,
  known or not); checks are serialized; an unknown user costs the same
  PBKDF2 as a known one; compares are constant-time; a disabled account
  looks like a wrong password. A session carries its account's role: an
  apply or rollback with one sends only `{replay?}`, and a role or PIN
  beside it is refused (400), so nothing in a request raises it. A
  session goes wherever the box token goes (replays, drafts, chat;
  `session-scope`), except `/mcp`, which takes the box token only and
  audits no person. So does a role-PIN session on a box without
  accounts: knowing the operator PIN now opens what the box token opens,
  except apply above the operator's tier.
  Logins that worked and wrong passwords are audited with the account; a
  name is logged or audited only if it is an account (a password typed
  as a user name never lands in a log); refusals while locked are only
  logged, so an unauthenticated flood cannot fill the audit log.
  `GET /api/policy` says which applies (`credentials`: `pins`,
  `accounts`, `unavailable`); the canvas's review screen signs in with a
  user and masked password there, or with a role and its masked PIN on a
  box without accounts, and the session is the browser's `HttpOnly`
  cookie (Box API, above), never the page's.
- **Evidence bound to content.** `POST /api/proposals/{id}/replay` (or
  `/api/snapshots/{id}/replay` for a rollback) replays what runs and the
  target over the recorder's window (`replay::replay` twice, then
  `compare`) and keeps the result with both snapshot ids. A target with
  another map or calendar runs against its own (`replay::propose_change`):
  a signal the recording lacks is missing there, its readers held, and
  the evidence's `reload` says which (`unrecorded`, `complete`, `note`).
  The ids hash the map and calendar, so evidence binds to them too.
  `POST /api/projects/{p}/replay` takes an empty body or an object with
  `io_map` (a map text replayed in place of the project's stored `io.map`
  for that one replay, held to what a stored file may be, never stored)
  and `replay`; anything else is 400, text a stored file may not hold 422,
  and a proposal's or rollback's replay refuses an `io_map` (400). Its 201
  gives `io_map_sha256`, the SHA-256 of the map text replayed (the given
  one, else the project's own; `null`: it has none), and the audit line
  of a replay on a given map carries that hash, never the text.
  With a given map (a Skipper's) the replay runs the program on
  stand-ins (`replay::replay_standing_in`): a real input a module reads
  that the box has no recording of (absent, another type or role, never
  answered, a `sim` on the box, or forced while recorded: `Recorder`
  keeps when a force held a channel, in preallocated slots, so the scan
  allocates and waits for nothing) is read as FALSE, 0 or the type's zero
  for the whole replay, so the module runs. The 201 lists them
  (`stand_ins`), the inputs fed from the recording (`recorded_inputs`)
  and whether every module had a real scan (`every_module_ran`). A replay
  with stand-ins is kept as such (`Evidence::stand_ins`) and is never
  evidence: a deploy, apply or rollback citing it is refused (428), even
  though its content id is the same as a replay without them.
  A deploy to a Skipper (`box_projects.rs`) fixes what it sends when it
  starts: the program, the map made from the Skipper's list, and that list
  (`Frozen`). Every check, replay and map step carries the deploy's
  number, and an answer of another deploy, or one already taken, drives
  nothing. It always replays, on that map, and goes on only when the
  201's `io_map_sha256` is that map's SHA-256, the replay says what ran
  and on what, every module ran and none faulted. An edit or save of the
  project before the Skipper has the map, another project, a start over
  or a changed Skipper list ends it at once; once the map is saved the
  replayed program goes. An apply that
  needs one names it (`"replay": N`) and is refused (428) unless its base
  is exactly what runs and its content exactly the target, over at least
  `min-replay`: an old replay, or one of other content, never counts.
- **Apply = check, swap, commit, as one.** `POST .../apply` and
  `POST /api/snapshots/{id}/rollback` take a login session (an
  account's, or a role-PIN one) and `{replay?}`, or (no accounts) the
  token and `{role, pin, replay?}`; in
  order: target known; draft not stale (its base is what
  runs, else 409); tier and rule; role (the session's, or the one named)
  at least the rule's (403, no PIN
  spent); evidence (428); PIN (403/429; a session's password was checked
  at login); every module compiles (422); another map or calendar
  loads (422) and the modules bind to it (409). Then the scan thread runs
  `Runtime::reconfigure` between ticks (or, with another map or calendar,
  the reload below) (refused: nothing changed, 409; not
  taken within 5 s: the job is withdrawn and can never land later), the
  store commits the target with author, prompt, approver (`USER (ROLE)`
  for a session, `ROLE (PIN)` for a PIN) and
  time, and the API's view of the box moves to it; if the commit fails the
  scan thread is swapped back (500). Applies are serialized, so of two
  racing conflicting proposals one wins and the other is stale. Needs
  `--store`. The response names the previous snapshot as the one-call
  undo.
- **Audited, every path.** Every apply, rollback and replay, refused or
  not, is an audit entry with time, status, role (once the body parsed),
  the person (`user`, for every call made with a login session), and
  target and base snapshot ids; an apply that acts writes one entry before
  (so a full log stops it) and one after.

## Map and calendar reload (`map-reload`, built)

An apply or rollback whose I/O map, calendar or WASM driver files differ from
what runs reloads them on the running box, through the same approval path
(always `output-affecting` for a map, `logic` for a calendar with the same
`drive` lines). `POST /api/proposals` takes `{kind: io_map|calendar, text}`;
any snapshot can be rolled back to. Contract in `tests/reload.rs` (real
threads, the Modbus simulator over TCP).

- **Sequence** (`api/swap.rs`): load the new `Layout` (table + calendar)
  and bind the modules to it, both before anything moves; `LinkSet::plan`
  builds the links the new map needs with their drivers opened (one that
  will not open: 409, nothing changed); stop and join the links of
  removed or changed devices; the scan thread, between two ticks with the
  table locked, carries every unchanged signal into the new table
  (`SignalTable::carry_from`), rebinds the modules (`Runtime::rebind`),
  evaluates the new calendar, swaps the table and restarts the recorder
  on it, as one step; then (refused: the stopped links resume as they
  were) every output point the new map dropped from its device is written
  to its safe value through the stopped link's own driver, and the new
  links start. Then the store commits; if that fails the old change set
  is reloaded the same way (500).
- **No glitch.** A signal whose name, type, direction and binding are
  unchanged keeps its value, command and point error; a link whose device
  line and points are unchanged never stops (links find their points by
  name, device and address whenever the table's epoch changes, and never
  touch a point the table no longer binds to them). A restarted link
  rewrites the carried command, the value the device already holds; a
  driver with the same device line is carried into it (connection, `box`
  channels). An unchanged signal's point is never sent to safe on the way
  (pace params `poll_ms`/`timeout_ms` do not make it another device).
  Property-checked over 50 reloads across four map/calendar variants.
- **Safe.** What no healthy module drives takes the new map's safe value
  in the reload step: undriven outputs, and outputs of held or faulted
  modules (so a new safe value reaches the device at once). Added outputs
  start safe. Removed outputs are written safe before their link is
  dropped; if the device does not answer that cannot happen (the box only
  reaches a device through its link), and the apply says so in
  `reload.notes`: the device's own comm watchdog is the backstop.
- **`screen` outputs** (the retired floor screen's tiles) carry like any
  other signal; with no layout file there is nothing they must fit.
- **Around it.** Sinks rebind their emits by name; the API's catalog,
  device list and replay table follow. The recording restarts, so the
  next replay's window starts at the reload. A published live view from
  just before the catalog moves can be read against the other one for a
  moment (display only).

## Projects on the box (`projects`, built: server side)

The editor's projects (docs/UI.md "Projects", build step 2):
`helmsman_plc::project` (folders, rules, `build`, `zip`) and
`api/projects.rs` (routes); contract in `tests/projects.rs`. Every
release opens every older project: `tests/project_compat.rs` lays down
one frozen project per release (`tests/fixtures/projects/<release>/`,
the first `unreleased-20261107`) and opens, builds, scans and tests it
on the current build; a construct the build no longer accepts is a
listed problem on its file and line, and the project still opens.
`helmsman-plc --projects` turns it on: projects live in
`<state-dir>/projects/<name>/` (`/var/lib/helmsman-plc/projects/` on a
Pi), the store defaults to `<state-dir>/store/`, and the box boots the
store's head, or nothing (zero modules, the adapter up) before a first
deploy. `--projects` takes no PROGRAM, `--module`, `--module-dir`,
`--io-map` or `--calendar`.

- **A project is a folder** of free-form `.st` files (any PROGRAMs,
  FUNCTION_BLOCKs, FUNCTIONs and TYPEs, compiled together), plus an
  optional `io.map` (the I/O map it runs with, `helmsman_io::text`), an
  optional `diagram.layout` (the diagram's shared arrangement, below;
  the build ignores it) and an optional `project.settings` (`author`; `program NAME scan_ms=
  i= q= m=`; `param PROGRAM NAME TYPE VALUE ...`, a manifest's param
  line), and optional WASM drivers its map names, `drivers/NAME.wasm`
  ("WASM drivers"; they come in with its `.zip`). Many are stored; one
  runs; editing or saving one never touches what runs (a driver file is
  read at the next deploy or map reload, as the box's are).
- **Names and contents.** A project is 1..=48 of `a-z 0-9 _ -` (lower
  case, so a case-folding file system never merges two); a file is
  `NAME.st` (1..=64 of `A-Z a-z 0-9 _ -`, no case-only twins), `io.map`
  or `project.settings`, or a file this release has no use for and
  **keeps** (a newer release's: `helmsman_project::kept_name`, 1..=64 of
  `A-Z a-z 0-9 _ - .` starting and ending with a letter or digit, no
  `..`, no reserved name: a fixed file in another case, `revision.json`,
  `page.md`, `drivers`, a DOS device name, `.st` / `.eds` / `.wasm` in a
  form not otherwise valid). A kept file is plain text under the same
  size caps, at most 64 of them, never parsed or run; the build lists it
  as a problem ("not used by this release: kept"), and a read, a replace,
  a `.zip` and the revision history carry it byte for byte. Checked after
  percent-decoding, so `..`,
  `%2e%2e`, `a%2fb`, `a\b`, `C:` and NUL name nothing. Contents are
  UTF-8 without NUL, other controls (tab, CR, LF aside) or bidirectional
  overrides (no Trojan Source in reviewed code); at most 256 KiB a file,
  64 `.st` files and 900 KiB a project, 256 projects. Symbolic links
  under the folder are never followed.
- **Writes** are atomic (temporary file, rename) and serialized for the
  whole folder, so a deploy or a download reads each file whole, before
  or after a racing save. A save may name the version (SHA-256) it read
  (`version`, or `null` for "new only"): a stale one is 409, so two
  editors never silently clobber each other.
- **Examples** (`helmsman_canvas::playground::EXAMPLES`; Nick,
  2026-11-05, which retired the starter machines and templates, kept in
  git history): five short programs, one idea each, as the first chapters
  of a Structured Text book teach them. Inputs are `VAR_INPUT`s the I/O
  tab switches, outputs `VAR_OUTPUT`s it shows. An example opens
  read-only; picking one asks for a name and makes a project of the
  program and an `io.map` derived from its ports
  (`sim_projects::example_project`, `example_io_map`). The box has no
  route for them: the canvas sends the new project as its `.zip`
  (`box_projects::create_from`). A project opens on its `main.st` when it
  has one. Tests: `playground_tests.rs` (each compiles, draws and has
  I/O, and stays short) and `box_projects_tests.rs` (each deploys against
  the real API). The edge node's bench programs, the old batch mixer
  among them, live in `crates/helmsman-node/bench/`.
- **Build** (`project::build`): each PROGRAM becomes a module named as
  the PROGRAM in lower case. Its `module.st` is every file in name
  order under a `(* file NAME *)` line with every other PROGRAM blanked
  to spaces (line breaks kept), so it is one self-contained unit with one
  PROGRAM and a module line is a line of one file: compile errors come
  back as `{file, line, col, message}`. Its manifest is generated:
  `reads` its signal `VAR_INPUT`s, `drives` its `VAR_OUTPUT`s, `author`
  the settings' (else `project NAME`), schedule and windows from the
  settings (else `--scan-ms` and no windows; the only PROGRAM of a
  project gets the whole image, like a bare program). The same files
  always build the same snapshot. The project's `io.map` is the map; the
  calendar is carried over from what runs. The WASM drivers its map
  names are its own `drivers/NAME.wasm` files, then the box's ("WASM
  drivers"): files, not part of the snapshot.
- **Deploy is an apply** (`approve::apply` with `Target::Project`): the
  build is the target change set, then the same steps as an apply:
  tier from the diff, the policy's role and replay rule
  (`POST /api/projects/{p}/replay` makes the evidence), compile, swap
  between scans (`swap.rs`, state carried by name), commit with author
  `project NAME`, approver the engineer. A project that does not build is
  422 with its diagnostics and nothing changes; rollback is the snapshot
  rollback it always was. A deploy records `NAME SNAPSHOT` in
  `<state-dir>/running-project`; `GET /api/running` says which project
  that is and whether it is still what runs (a later apply or rollback
  moves the head, and `current` goes false). The running project cannot
  be deleted; a rename carries the record.
- **Warnings** (`checker-warnings-shown`): what a build has to say that
  does not stop it, `build::build_noted` returning them beside the
  result, an error or not (`Built::problems` for a good build). Today:
  the checker's (`helmsman_iec::compile_warned`, so a PROGRAM with an
  error still lists its RETAIN warnings) located at their file and line
  like errors, and a `diagram.layout` that will not read. One shape end
  to end: `{file, line, col, message, severity}` in the check answer's
  `warnings` (an older box has no such field and the canvas reads none),
  `severity` `"warning"` here and `"error"` on `diagnostics`. The ST
  lints (`st-lints`) add an optional `id` and a `blocking` flag to a
  warning, and an `overridden` reason when a pragma lifts it; the canvas
  already reads the first two (`projects::Diag`) and a reader that does
  not know them ignores them. The canvas lists errors first
  then warnings under the editor (a warning with the word `warning`
  before it and the warning colour), marks a warning line with a thick
  underline and no red ground, and logs them as one Messages warning;
  the browser simulation does the same from `Session::warnings`. A
  deploy takes no warnings into account, except a blocking lint (below),
  but its answer lists them like the check does. `POST /api/proposals/check`
  (a draft) lists those of a module's ST source, built by the same
  `build::warning_diags` as the project check, and the stored proposal
  carries the list. `POST /api/proposals/{id}/apply` answers with the
  stored proposal's list (a clean one `[]`, a proposal stored without the
  field no key). A rollback answers no `warnings` key: it replays a
  snapshot nobody built or checked this time, so it claims no list. The
  field is additive on every answer: an older box has none.
- **The lint pass** (`st-lints`, `helmsman_iec::lint`, docs/help/lints.md):
  a pass over the parsed syntax tree, apart from the checker (so a source
  that does not compile still lists what it can), that gives each finding
  a stable id (`PLCOPEN-CP<n>` / `PLCOPEN-L<n>` where the PLCopen Coding
  Guidelines number the rule, `HELMSMAN-L<n>` otherwise; docs/SOURCES.md
  has rule and page), a position and a `blocking` flag. Two block:
  `HELMSMAN-L1` (a function block instance called inside a condition) and
  `PLCOPEN-CP12` (an output written in more than one place). A pragma
  `{lint: off ID "reason"}` on the finding's line overrides one: it stays
  listed, advisory, with the reason. The pass reads pragmas from the
  source text, so the lexer is untouched. Three consumers: `build_noted`
  adds the findings to a module's problems (`Diag.id`, `blocking`,
  `overridden`), and `POST /api/projects/{p}/deploy` refuses with 422
  (`held`, the findings, how to override) while one blocks, before the
  approval path and with nothing changed; the audit line of a deploy that
  went out with an override names the id, file, line and reason (user
  text, escaped and bounded by `clean`). `verify::check` adds the
  findings an Agent answer introduces (those the project did not already
  have): a blocking one is a failure that holds the answer like a compile
  error, the rest go to the retry message like a red test and are a
  warning after the retries. The browser simulation lists them in its
  rows and refuses its Deploy for a blocking one. A box's agent path has
  no twin of `verify::check` (card `warnings-box-gaps`): a box shows the
  findings in its check answer and refuses a deploy, and nothing more.
  Requirement tests (`test_*.st`) are not linted, and an `ASSERT` call
  is never flagged by L1.
- **ZIP** (`project::zip`, in the `helmsman-project` crate since the
  simulation uses it too; hand-written on APPNOTE 6.3.10; DEFLATE through
  `miniz_oxide`, already in the lockfile): a download is the files
  stored, sorted, with fixed timestamps, so download, upload, download is
  byte-identical. An upload (2 MiB body) is hostile: at most 128 entries
  and 900 KiB uncompressed (declared and actual; each entry inflates into
  at most its declared size, then CRC and length must match), no ZIP64,
  encryption, symlinks or other non-files, names UTF-8, local and central
  headers agreeing. One common top-level folder (a plain name, never
  `..`) is stripped and `__MACOSX/` and `.DS_Store` skipped; anything
  else must be a project file name (a kept one too) at the top level or a
  WASM driver,
  `drivers/NAME.wasm` (NAME a slug; "WASM drivers"), so zip-slip names
  are refused, not cleaned. A refused upload writes nothing, and a
  replacing one leaves the old project whole until the new one is in.
- **Import** (`POST .../import?file=F`): `F.st` as it is; `F.xml`
  (PLCopen TC6) lowered to `F.st` by the existing importer; `F.L5X`
  (Rockwell ladder) converted to `F.st` by `helmsman_iec::ladder` (below,
  "L5X ladder import"), or 422 with every problem, each at its program,
  routine and rung (the first 20 in the message, then a count). An
  L5X's periodic tasks also write `program TASK scan_ms=N` into
  project.settings (`helmsman_project::settings::set_scans`: a missing
  line is added, a bare one gets `scan_ms`, an engineer's `scan_ms` is
  kept and named in the response's `notes`); the playground does the
  same.
- **The engineer gate.** Every write (create, copy, rename, delete,
  save, upload, import, replay, deploy) needs a login session of an
  engineer or above (an account's, or the engineer's role-PIN session on
  a box without accounts). The box token alone is 403 there: the agent
  drafts proposals, never edits the editor's files. `check` takes the
  token or any session; reads take any session, like every `GET`
  (card read-lock). Every mutating call is audited with the person.

Endpoints (also in `api/projects.rs` and `GET /api`):

| route | who | body / answer |
| --- | --- | --- |
| `GET /api/projects` | session | `{projects: [{name, running}], running}` |
| `POST /api/projects` | engineer | `{name}` or `{name, from}` (copy); 201 |
| `GET /api/projects/{p}` | session | `{name, running, files: [{name, bytes, version}], drivers: [{name, bytes, sha256}]}` |
| `DELETE /api/projects/{p}` | engineer | 409 for the running project |
| `POST /api/projects/{p}/rename` | engineer | `{to}` |
| `GET /api/projects/{p}/files/{f}` | session | `{name, text, version}` |
| `PUT /api/projects/{p}/files/{f}` | engineer | `{text, version?, page?, what?}` (a draft; `page`: the Describe change's History entry, `what`: what was asked, the revision's description); `{name, version, bytes}` |
| `DELETE /api/projects/{p}/files/{f}` | engineer | |
| `POST /api/projects/{p}/check` | token or session | `{ok, snapshot, modules: [{name, file, reads, drives}], approval, diagnostics: [], warnings: [{file, line, col, message, severity: "warning"}]}`, or 422 `{diagnostics: [{file, line, col, message, severity: "error"}], warnings: [...]}`. `warnings` never stop a check, a save or a deploy |
| `POST /api/projects/{p}/tests` | token or session | `{ok, red: [line], untested, tests: [{file, requirement, state, passed, why, scans, elapsed_ms}]}`; `state` is `passed`, `failed` or `untested` (never red) |
| `POST /api/projects/{p}/requirements` | engineer | `{text, name?}`; an event stream: the agent writes the requirement's test (see Requirement tests) |
| `POST /api/projects/{p}/replay` | engineer | sim replay evidence, as `POST /api/proposals/{id}/replay` |
| `POST /api/projects/{p}/deploy` | engineer | `{replay?}`; as apply, plus `project: {name, recorded}` and `warnings: [{file, line, col, message, severity: "warning"}]` (the check's list; an older box has none) |
| `GET /api/projects/{p}/zip` | session | `application/zip` |
| `POST /api/projects/{p}/zip[?replace=true]` | engineer | `application/zip` body; 201 new, 200 replaced |
| `POST /api/projects/{p}/import?file=F[&replace=true]` | engineer | the file's bytes; 201 `{name, version, bytes}` |
| `GET /api/running` | session | `{project, snapshot, running, current}` |

**In the Editor** (`helmsman-canvas`: `box_projects.rs` decides,
`box_view.rs` draws, `projects.rs` is the Files sidebar the simulation
shares; contract in `box_projects_tests.rs`, against this API with real
accounts). A box without `--projects` (`GET /api/projects` 404) keeps the
module view. Otherwise:

- **Sign in** is in the header: the box's own login panel (user and
  password, or role and PIN), the session the browser's `HttpOnly`
  cookie. Signed out or below engineer, the ST is read-only and every
  write control is disabled, with why on hover; a 401 on any project
  call signs the header out.
- **Files** lists the projects (the running one marked), the open
  project's files (every file is read on open; a dot marks unsaved
  edits), and new, copy, rename and delete for both. A file rename is a
  write of the new name (`version: null`, never over another file),
  then a delete of the old.
- **Save** writes every edited file with the version it read; a 409 says
  someone else saved it and offers Reload (the box's text, the edits
  here dropped). **Deploy** saves first, then `check`, then `replay` when
  `approval.needs.replay` says so (or the deploy answers 428), then
  `deploy` citing it, and says what runs (project, modules, snapshot). A
  422 lists every error as `file:line:col`; a click opens the file at the
  line. A click on a block of the running project's diagram opens its
  file at its line (`(* file NAME *)` headers in the build).
- **Upload** (⋯): a `.zip` becomes the project its file name says
  (`projects::slug`), a taken name offers Replace; any other file is
  imported into the open project, and a refusal (an L5X outside the
  ladder subset, 422) is shown in the box's words. **Download**: the browser fetches `GET .../zip`.

**In the simulation** (`sim_projects.rs`, the same Files sidebar and
header; contract in `sim_projects_tests.rs`): projects live in the page's
`localStorage` (`helmsman-projects 1` JSON, every project held to the
rules on read; every access wrapped, and a page whose storage throws
keeps them in memory and says so). The built-in examples are read-only
projects (named after their PROGRAM): they open and edit like any other,
and Save keeps a copy under a free name. The build is the box's (one
`.st` as it is; several in name order under `(* file NAME *)` lines), so
errors and block clicks map to a file and line. Typing only checks
(`Session::check`: errors marked, the program running and its diagram
untouched); Deploy compiles and runs it in the page (`Session::deploy`),
a hot swap as on a box (retained state carried by name and type, the image
and the clock kept, the notice naming what could not be carried), and a
project that does not compile is refused with the old program still
running, as on a box. Upload and Download use `helmsman-project`'s `.zip`;
`.st`, `PLCopen` `.xml` and `.L5X` import into the open project. An
L5X goes through the box's converter (`helmsman_iec::ladder`, wasm-safe),
so it becomes the same `.st` the box makes, or is refused whole with the
box's list of reasons (`sim_projects_tests.rs`).

**Pane layouts** (`pane_layout.rs` in the canvas, `api/pane_layouts.rs`
on the box; contract in `pane_layout_tests.rs`, `ui_tests/layouts.rs`,
`box_projects_tests.rs`, and the box's `tests/pane_layouts.rs` and
`tests/accounts.rs`). A layout is where the editor's side tabs sit (left,
right or hidden, in order), which tab each side shows, which panes are
open, whether the Messages are open and the three pane sizes. One text holds a
list of them, `{"format": "helmsman-pane-layouts 1", "layouts": [...]}`:
it is what the browser stores (`helmsman-canvas/pane-layouts`, at most
32), what Export downloads and Import reads, and what the box answers.
The box keeps one list for everyone in the state directory's
`pane-layouts.json` (written atomically; a file that does not read is
none): `GET /api/pane-layouts`, `PUT /api/pane-layouts` (one layout, kept
under its name, 4 KiB at most, 413 past it) and `DELETE
/api/pane-layouts/{name}`. A change needs an engineer's login session
(403 for an operator or the box token) and is audited. The box refuses a
layout that breaks a rule whole (400: the name, an unknown tab, a tab
placed twice, a shown tab not in its pane, a size outside 120 to 1600
pt) and keeps only a layout's fields; past 32 a new name is 507. The
page reads the box's answer as it reads a file, as hostile. Names match
without regard to the case of ASCII letters, on both sides.

**The diagram's arrangement** (`arrangement-persist`; `arrange.rs` in
the canvas, the file format in `helmsman_project::layout`; contract in
`arrange_tests.rs`, `box_projects_tests.rs` and `sim_projects_tests.rs`).
Two layers. The shared default is the project's `diagram.layout`
(`helmsman-layout 1`, one tab-separated `move` line per block: POU, which
of the blocks with that label and text, offset, label, text; at most 4096
moves, offsets within ±10⁶, refused whole when it does not read, on a
save and in an upload). The same file holds the folds the reader opened
(`open`), the on-request folds (sections, arms) the reader folded
(`collapse`) and where a folded block was dragged (`foldmove`), each by
POU and `Fold::key`, under `helmsman-layout 2` (at most 4096 such lines).
Readers take both versions; the writer writes version 1 unless there is
fold state, so a project that never folds stays readable by older pages
and boxes, and a version 1 file with a fold line is refused. A key the
program no longer has is dropped on load and not written back. The
tweaks carry the same lines (fold state toggles against the default:
`FoldState` in `st_view.rs`). On a box it is the running project's, read with
the project list and saved by Save as default as an ordinary file write
(engineer only, with the version read: a stale save is 409 and read
again); in the simulation it is a file of the browser-stored project
(not of a read-only example). Personal tweaks are offsets on top of the
default, kept in the browser's `localStorage`
(`helmsman-canvas/arrangements`, every access wrapped, at most 32 views,
the least recently changed dropped), keyed by view (`box:PROJECT`,
`box-modules`, `sim:PROJECT`). A new default reaches a screen with its
tweaks still on top. Blocks are matched by POU, label, text and
ordinal, so an edit that renumbers them keeps both layers; one
arrangement per POU serves every module that uses it. Reset layout drops
the tweaks; a second step stores the automatic layout as the tweak.

 `scripts/pi-deploy-plc.sh` installs the
binary and the canvas and runs `helmsman-plc --projects`
(`PLC_MODE=program` keeps one program file). Its unit runs `helmsman-plc
project seed NAME FILE.st` before every start (`project::seed`): only on
a first install (no project, nothing deployed) it makes the project, for
an engineer to open and deploy; the store stays empty and the box boots
running nothing until that first deploy (card `seed-deploys`: no store
commit skips the approval path). Afterwards it touches nothing.
`scripts/pi-account.sh` makes the engineer login.

### L5X ladder import (`l5x-import`, built)

`helmsman_iec::ladder` (`mod.rs` the converter, `rung.rs` the rung
neutral text, `lib.st` the Logix semantics in ST); contracts in
`helmsman-iec/tests/ladder.rs` (fixtures, refusals, hostile files) and
`tests/ladder_equiv.rs` (the proof below). Card `l5x-scope`: the ladder
subset converts, the rest is refused, and either the whole export
converts or nothing is written.

- **Subset.** XIC, XIO, OTE, OTL, OTU; branches (legs may be empty);
  ONS, OSR, OSF; TON, TOF, RTO, CTU, CTD, RES; EQU/EQ, NEQ/NE, LES/LT,
  LEQ/LE, GRT/GT, GEQ/GE, LIM/LIMIT (both the old and the v36
  mnemonics); ADD, SUB, MUL, DIV, MOD, CPT (`+ - * / MOD`, negation,
  parentheses), MOV/MOVE, CLR, COP between elements of one type; JSR to a
  ladder routine of the same program, without parameters, as the last
  instruction of its rung (inlined there under the rung condition, each
  call site a copy; recursion, more than 25 levels or more than 4 MiB of
  inlined text is refused). Tags of controller and program scope of type
  BOOL, SINT, INT, DINT, REAL, TIMER, COUNTER and arrays of them, with
  constant subscripts; bits of integers (`Word.5`); aliases of such tags
  (replaced by the tag they name).
- **Semantics** (each from RM003's execution table or flow chart, pages
  in docs/SOURCES.md): a rung runs left to right with a rung condition;
  a branch gives each leg the condition at its start and ORs the legs. A
  TIMER or COUNTER stays a structure (`LOGIX_TIMER`: PRE, ACC, EN, TT,
  DN and a hidden `LAST`; `LOGIX_COUNTER`: PRE, ACC, CU, CD, DN, OV, UN)
  the rungs read and write; TON/TOF/RTO/CTU/CTD are stateless blocks in
  `lib.st` that copy it in and out and follow the flow charts: ACC in ms
  from the scan's clock (a TON on `T#100000d` read once a scan, so a
  scan sees one time), overflow pinning ACC at 2147483647, a negative
  PRE or ACC faulting the program (Logix's major fault 4/34), counters
  wrapping with OV/UN and DN left alone while either is set. Numbers
  follow Logix's conversions: SINT and INT widen to DINT, an operation is
  REAL if any operand or the destination is, a REAL stored in an integer
  rounds to the nearest (ties to even) and keeps the low bits, narrowing
  keeps the low bits; integer DIV by zero gives Source A, MOD by zero 0
  (CPT's `/` and `MOD` too: RM003 does not say, see SOURCES). Before the
  first scan the PROGRAM runs Logix's prescan once (`LOGIX_PRESCANNED`):
  OTE clears, ONS/OSR arm, OSF clears, TON/TOF/RTO reset as their
  Prescan rows say, CTU/CTD set CU/CD, every called routine once.
- **Shape.** One file (`F.st`): a header with the notes (a periodic
  task's rate, renamed tags, tags left out), only the helpers it uses,
  then one `PROGRAM` per Logix task, named as the task, running its
  programs in order from each main routine. A program's `Input`/`Output`
  parameters of an elementary type are the PROGRAM's `VAR_INPUT`/
  `VAR_OUTPUT` (the box's ports, bound to signals); every other tag is a
  `VAR` with its decorated initial value (RM014 pp.43-46) and the
  timers' and counters' pseudo-operands (RM003 p.856). Program tags of
  two programs in one task that share a name, or that shadow a
  controller tag, become `PROGRAM_TAG`; a tag whose name ST keeps
  (`Log`, `Max`, `Limit`) becomes `Log_tag`. An export without tasks is
  one PROGRAM named as the controller. A periodic task's `Rate` (whole
  ms, RM014 p.313) is its PROGRAM's scan (`Converted::scans`, written to
  project.settings by the import); a continuous task's PROGRAM runs
  every base scan, as the note says. Every PROGRAM is compiled before
  it is returned: a converter fault is a refusal, never a broken file.
- **Refused**, each with its place: any other instruction (add-on
  instructions named as such), FBD, SFC and ST routines (Logix ST calls
  instructions IEC ST lacks), tags of other types (UDTs, LINT, STRING,
  CONTROL, module I/O such as `Local:1:I.Data.3`, also through an alias),
  indirect subscripts, produced/consumed and InOut tags, constant tags
  written, JSR with parameters or inside a branch, JSR to the main
  routine, programs in no task or disabled, event tasks, periodic tasks
  whose `Rate` is not a whole number of ms from 1 to 10000 (refused, not
  clamped: a clamped or default scan runs the logic at a period it was
  not written for), a controller
  tag two tasks use (the box's PROGRAMs share no memory), conflicting
  pseudo-operands, malformed rungs. The file passes the L5X reader's
  limits (no DTD so no entities or XXE, nesting 256, 8 MiB, 100 000
  items); rungs nest at most 32 branches and 1000 instructions.
- **Not reproduced:** math status flags and minor faults (no tag
  changes), `S:FS` and other system values (refused as unknown tags),
  forces (noted), the microsecond clock (a timer reads the scan's ms).
- **The proof** (`tests/ladder_equiv.rs`): random rungs from the subset
  (branches three deep, every instruction, a JSR to a subroutine, bits,
  arrays, SINT/INT/DINT/REAL mixes and extremes) run through a reference
  evaluator written in the test from RM003 and through the converted ST
  on the interpreter, with random inputs and scan times; every tag must
  match after every scan and a fault must come on the same scan (400
  property cases and 200 fixed seeds; the fixed run also checks that
  most programs run all 40 scans, so it is never vacuous). A real Studio
  5000 export is still to come (`l5x-real-export`).

### Stop, run and restart a module (`monitor-box-run-stop`, built)

`Runtime::stop`, `run` and `restart` (`runtime.rs`), the control job on
the swap channel (`api/swap.rs`, `Control`), and the routes
(`api/control.rs`); contract in `tests/run_stop.rs` (with a property
test over any mix of stops, runs, restarts and ticks) and the `control`
tests in `tests/projects.rs`; the Monitor's buttons in
`box_projects_tests.rs`.

- **What.** `POST /api/modules/{name}/stop` makes the module
  `Status::Stopped`: not scanned, its `%Q` window zero and its output
  signals at their safe values at once, the other modules on their
  schedule. `run` scans it again with its state as it was, on its own
  phase, so the stop counts as neither scans nor overruns (it also clears
  a fault). `restart` is a cold restart (`Logic::reset`), on its phase
  too. Each is idempotent.
- **When.** The scan thread does it between two ticks with the table
  locked, like an apply; a job not taken within the swap wait is
  withdrawn and never lands later (503).
- **Who.** An engineer login session of at least the role the policy
  names for `output-affecting` (a stop moves outputs), without the
  replay; the box token, a PIN alone's lesser roles and an operator get
  403. Every outcome is audited, refusals too, and only a module the
  catalog lists is named in the audit.
- **How long.** Until a run or a restart. A deploy, swap or reload keeps
  a stopped module stopped (a faulted or held one still restarts
  running); the box restarting starts every module.
- **Seen.** `state: "stopped"` with `stopped_by` and `stopped_at` in the
  module's `status` (`/api/modules`, `/api/modules/{name}`, the values
  stream); `stopped` in the site counts and in OPC UA's module state.

### Open control: screens with no sign-in (`hmi-box-open-controls`, API built)

`api/hmi.rs` (routes, setting, budget), `approve::apply_open` (the
write's apply) and `control::act` (Stop, shared with the signed-in
route). Nick, 2026-12-13: "open, per box, off by default". The Skipper's
half is docs/EDGE.md, "A write over the Skipper's own API".

- **Off unless an engineer turns it on.** `PUT /api/settings/open-hmi`
  `{open}` takes the session that may stop a program (an engineer, at
  least the policy's `output-affecting` role; the box token is 403), is
  audited before it acts (a full log turns nothing on) and is kept in
  `<state-dir>/open-hmi.json`. A missing or unreadable file is off (the
  journal says why). `GET /api/settings/open-hmi` (any session) says
  whether it is on, who set it last and when.
- **What it opens.** Only `/api/hmi`: `GET /api/hmi` lists every param
  of the running programs (value, type, min, max, unit, `write`: `open`
  or null) and each program's status; `PUT
  /api/hmi/values/{module}/{param}` `{value}` changes one param inside
  its range; `POST /api/hmi/stop` stops every program and `POST
  /api/hmi/modules/{name}/stop` one. No credential is needed or read
  there. Run, Restart, deploys, signals, forces and every other route
  keep their sign-in. While it is off every `/api/hmi` route answers 403
  with the reason and `open: false`: 403 rather than 404, so a page
  tells "the engineer has it off" from an older box without the routes
  (which answers 401, as for any route without a session).
- **Which values.** The box's own mark for a value someone at the
  machine sets is a `param` (a manifest line, or a project's
  `project.settings` line), and the approval policy already lets the
  operator role change one inside its range (the `param` tier). A box
  whose policy keeps that tier to the engineer, or wants a replay for
  it, lists its params with `write: null` and refuses the write (403).
  There is no per-value `locked` as on a Skipper. Signals are not on the
  list: nothing marks which an open screen may read.
- **The write** is the param proposal's change made under the apply
  lock from what runs at that moment (two screens changing two values
  never undo each other): classified from the two change sets (it must
  be `param`), compiled, swapped in between two scans and committed as a
  snapshot (author and approver `open HMI (ADDRESS)`), so the history
  and a rollback cover it, and the box comes back with it after a
  restart. A project's next deploy sets its params back to the
  project's `project.settings` (as any param proposal is). A value equal
  to the one held answers 200 `written: false` and commits nothing.
- **Answers.** 200 written; 400 a body that is not `{"value": ...}` or a
  value of the wrong kind (a whole number may come as `12`, `12.0` or
  `1.2e1`); 403 off, policy, or a web page that is not the box's own;
  404 no such value or program; 405; 409 no approval path, no store, or
  the program changed meanwhile; 413; 415 not JSON; 422 outside the
  range (the answer names it); 429 over the budget (`Retry-After: 60`).
  Every refusal says what was refused and "Nothing was changed."
- **Audit.** Source `hmi`, the screen's address in the detail, role
  `operator` on a write's entries: the 202 before and the 200 after a
  write, a refusal for a real value (policy, range), and every Stop that
  acted. A refusal that names no value (400, 404, 405, 413, 415) and a
  429 are only logged, as on the Skipper. An address can be set by
  anyone on the network: it says where to look, not who.
- **A flood.** The audit log refuses rather than forgets, so open
  requests share a budget of 20 audited requests a minute: past it a
  write is 429 and logged. A Stop is never refused for it; one that
  stopped something is always audited, one that found everything
  stopped is audited while the budget lasts and logged after. Each
  write is also a snapshot in the store.
- **Web pages.** A request that carries an `Origin` or a `Referer` is
  from a browser page and must come from the box's own page:
  `X-Helmsman-Request` and an `Origin` of this box (`login::same_origin`),
  and a `Host` that is the IP address the connection reached (or
  `localhost` on the box itself), which turns away a page elsewhere that
  points its own name at the box (DNS rebinding). A page opened by a
  name is refused for open control. A panel or a script sends neither
  header and is not asked. The box serves its own page, so its list of
  allowed pages is that one page; the Skipper serves none and keeps a
  list the engineer edits (card `skipper-open-writes-from-pages`).
- **Not built.** The Monitor reading `/api/hmi` signed out, and the
  switch in the page's settings: card `hmi-box-open-controls` in TODO.md.

### Forced inputs (`force-inputs`, built)

`helmsman_plc::force` (the set and how it applies) and `api/forces.rs`
(routes); contract in `tests/projects.rs` (`force` tests) and the
module's unit tests.

- **What.** An engineer pins an input to a value: an input signal (an
  `in` signal of the map or the calendar, never another module's output)
  with a value of its type, or an address of the box's input image
  (`%IXb.n`, `%IBn`, `%IWn`, `%IDn`, little-endian as the image is) with
  a value that fits. Forcing a forced point again replaces it; at most 64
  at once.
- **When.** Every scan, after the I/O read (the assembly copied into
  `%I`, the calendar evaluated) and before any module runs, the scan
  thread writes every force over what was read (`force::Reader::apply`).
  The API publishes a new immutable set on each change and bumps a
  generation; the scan picks it up with a `try_lock` and otherwise keeps
  applying the set it has, so it never waits on the API.
- **Who and how long.** `POST /api/forces` and the releases need an
  engineer session (the box token and lesser roles are 403). A force
  belongs to the session that made it (kept as the session token's
  SHA-256): it ends at that session's logout, and the API sweeps once a
  second for sessions that expired or were revoked, and for sessions
  with no request for 15 minutes (`forces::FORCE_IDLE`, checked by
  `Logins::used_within` against the session's last request, which it
  never restarts), and for forces made an hour ago (`forces::FORCE_TTL`,
  from the time the force was made on the sessions' clock; forcing the
  input again is a new force and a new hour): the force is released and
  the session stays signed in, so neither a closed laptop nor a page
  left open holds a force past those limits, whatever the session's own
  12 h. The audit says which: "its session ended", "its session made no
  request for 15 minutes" or "it was forced an hour ago". Every force
  ends when a project is deployed. Making, replacing and releasing are audited with the
  person; an automatic release is audited as the box's, with why.
- **Seen.** `GET /api/forces` lists them; `/api/signals` (and each
  signal) carries `forced`; the values stream carries `forced` per
  signal and a `forces` list; every trace (`GET .../trace` and its
  stream) carries `forces`, so the diagram marks forced points FORCED.
- **In the Editor.** For an engineer, an input signal's block on the
  diagram is a control: a BOOL flips, a number is typed and committed
  with Enter (or by leaving the field; Escape puts it back; nothing is
  written while typing, `canvas::commit`), and either forces it. A forced
  input is marked FORCED in the warning colour over its
  block and in the I/O tab, from the values stream; a banner over the
  diagram lists every force with release and Release all (disabled, with
  why, for anyone else). Address forces (`%IX...`) have no click: the
  diagram's reads are variables, and only map signals are clickable.

| route | who | body / answer |
| --- | --- | --- |
| `GET /api/forces` | open | `{forces: [{id, signal, address, value, by, at}]}` |
| `POST /api/forces` | engineer | `{signal, value}` or `{address, value}`; 201 the force |
| `DELETE /api/forces/{id}` | engineer | `{released: [id]}` |
| `DELETE /api/forces` | engineer | `{released: [ids]}` |

## Agent loop (`agent-loop`, built)

`helmsman-plc --relay URL --relay-token FILE [--relay-agent v7]` turns on
`POST /api/chat` (`helmsman-agent`, `api/chat.rs`; contract in
`helmsman-plc/tests/agent.rs`). The box holds a per-box relay token, never
a model API key, and names no model, prompt or tool schema: the relay
serves those per agent version (relay protocol v1). Which model answers is
the relay deployment's setting (`RELAY_MODEL` in `../agent-relay`; today
DeepSeek V4.1 Flash through OpenRouter), reported back as the `model` label
in `relay_usage`; the box treats it as a label.

- **The loop.** One user message: send the conversation to
  `POST /v1/agents/{version}/messages`, assemble the streamed assistant
  turn (text, `thinking` with its signature, `tool_use` from its
  `input_json_delta` fragments), run its tool calls in order, send every
  result back in one user message, repeat until `end_turn`. History is
  append-only and assistant turns go back exactly as streamed. A turn that
  fails (`relay_error`, the model API's `error`, a stream that ends without
  `relay_usage`, malformed events, a timeout) is discarded whole and none
  of its tools run; `refusal` runs nothing; a `max_tokens` turn's tool
  calls are answered unrun. Retryable failures are retried (2 s doubling, 0.4 s first when the request never reached the relay,
  jittered). Budgets per message: 24 model turns, 200k output tokens, 16
  tool calls per turn, 15 minutes; a spent budget leaves the tool results
  last, so the next message continues.
- **Relay-held sessions (protocol v2, `relay-v2-client`).**
  `--relay-agent v8` (and v9 to v11, the harness profiles) puts the
  conversation in the relay (`docs/relay-protocol-v2.md`,
  `helmsman-agent/src/session.rs`, the v2 loop in `agent.rs`). Which
  protocol an agent speaks is the relay's answer: the chat route asks
  `GET /v1/agents/{agent}` once and keeps the `protocol` it names (a bare
  name the relay does not know is asked again as `helmsman/{name}`, since
  the aliases stop at `v7`); v7 and older answer 1 and run exactly as
  above. The box opens a session (`POST /v2/sessions`) and keeps only its
  id in the chat's `Conversation`; each message and each step sends new
  input only: `user`, `tool_results` or `continue`
  (`POST /v2/sessions/{id}/steps`). The stream's text goes to the chat
  panel in the same `/api/chat` events, so the canvas is unchanged; tools
  the relay ran (`harness_tool`) show as a call and a result "run by the
  relay". The step ends in `harness_yield`: `tool_use` names the client
  tools, which run through the same executor and `<box-data>` envelope
  (a relay tool named in a yield is answered unrun, an unknown name too,
  at most 16 run per step, at most 64 named), and their results go back
  as one `tool_results` input; `continue` goes on; `end_turn`,
  `max_tokens` and `stop_sequence` end the message, `refusal` runs
  nothing. The box's 900 KiB history cap and its output-token budget do
  not apply here (the relay compacts); the step count (24) and the time
  (15 minutes) still bound one message. A message that stops before its
  input is sent (a budget, a relay failure) leaves that input owed: it
  goes first on the next message.
  A `harness_document` (`fetch_document` stored a manual or an EDS) is
  downloaded with `GET /v2/docs/{id}/raw` and kept as a drop-in under the
  v1 fetch's rules (the kind's size cap, the SHA-256 the relay named, a
  name the box accepts); anything else is refused in a chat line ("not
  saved to the project: ...") and nothing is stored. The id must be `d` and
  16 hex digits before it goes in a path. The model is not told the
  drop-in's id (the relay's own `doc_read` reads the document); the drop-in
  is for the person and the project. Failures behave like v1: unreachable,
  5xx and a refused token take the agent offline (the watcher and the rule
  fallback are unchanged); a failure after a step began asks the session
  where it stands (`GET /v2/sessions/{id}`) and sends `continue` instead of
  the input again; `session_busy` retries the same input. A session the
  relay no longer has (any 404 on a step) is reopened once: a message that
  started the run is sent again with a line saying what was lost, a task in
  the middle is stopped with `session_lost` and the next message starts
  clean. Not built: a bench run against a deployed relay
  (`relay-deploy-v2` on the relay's board), deleting the session when a
  chat is dropped (it expires on the relay in 7 days), the MCP route's
  `fetch_document` on a v2 profile (that route is v1's).
- **Tools** (the relay's `tools.json` names): `list_signals`,
  `read_signals` (`GET /api/signals`), `list_modules` (`GET /api/modules`),
  `read_module` (`GET /api/modules/{name}` and its `trace`),
  `draft_module` (kept in the conversation, the manifest object rendered to
  manifest text with every value checked so none can start a line),
  `check_module` (`POST /api/proposals/check`), `simulate_module`
  (`POST /api/proposals/replay`), `propose_change` (`POST /api/proposals`,
  only for a draft that checks clean and has been simulated; param changes
  as param proposals), and two reads of a device's own configuration
  (`GET /api/devices/config`, `GET /api/devices/{id}/config`):
  `list_device_configs` (which devices have configuration, and their
  configurator) and `read_device_config` (the facts: firmware,
  communication watchdog, each output's safe value and power-on state,
  EtherNet/IP and RESTful on or off; whether a snapshot exists and the
  drift from it; whether a console password is stored, as a yes or no). A
  device without configuration is answered "this device has no
  configuration", an unknown id with a refusal. The result carries an
  allow-list of keys and drops any key that looks like a secret, a second
  lock behind the box view, which has no password field; the password
  reaches no result, description, context or log. The tools say plainly
  that changes are the engineer's, in the Devices tab; the agent has no
  set, restart, import, snapshot or password tool, and explain mode runs
  both. A draft reaches the proposal list only when
  proposed, so the agent iterates on checker and simulator results before
  a human sees anything. Every input is parsed strictly and validated
  (unknown fields refused); a bad one is answered `INVALID_JSON` unrun.
- **Data, not instructions.** Every tool result is plant data (tag names,
  ST comments, manifest prompt lines, diagnostics quoting them) and goes
  back inside a `<box-data>` envelope that says so, as JSON with `<`, `>`
  and `&` escaped, so nothing inside can close it. A tool name the model
  makes up is answered "no such tool", unrun. No tool reaches `apply`,
  `rollback` or any write, and the box API enforces token, limits and
  audit on every call the tools make.
- **Chat route.** `POST /api/chat` (token, audited) takes
  `{message, session?}` and streams `session`, `text`, `tool_call`,
  `tool_result`, `proposal`, `retrying`, then `done` or `error` (relay
  unreachable: "the agent is offline, installed modules keep running").
  Conversations are in memory: 16 at most (idle ones dropped after an
  hour, oldest first when full), one message at a time each (409), two
  running at once (503 beyond), 900 KiB of history.
- **Draft routes.** `POST /api/proposals/check` (the checks
  `POST /api/proposals` runs, nothing stored) and
  `POST /api/proposals/replay` (`{draft, minutes}`: what runs and the draft's
  change set replayed over the last 1..=1440 minutes of the recorder's tap,
  on the approval path's plant, in the same JSON shape as the evidence
  replay): read-only, token-gated and audited like every other POST. A
  draft replay is never evidence; an apply cites a replay of the stored
  proposal (`POST /api/proposals/{id}/replay`), and only a role PIN applies.
  The agent holds the API token and nothing else: it has no tool that
  reaches `apply`, `rollback` or a PIN, and the token alone cannot apply.

## MCP on the box (`box-mcp`, built)

`POST /mcp` on the box API's listener (`api/mcp.rs`; contract in
`helmsman-plc/tests/mcp.rs`) serves the chat agent's tools to an
engineer's own MCP client (Claude Code, Claude Desktop): `claude mcp add
--transport http helmsman http://localhost:8080/mcp --header "Authorization:
Bearer <token>"` on the box or through an SSH tunnel; from the LAN,
`https://<box-name>:8080/mcp`, with the client trusting the certificate
part of the box's `tls.pem` (Node: `NODE_EXTRA_CA_CERTS`), since plain
HTTP from another host is refused (Box API, HTTPS). Sources:
`docs/SOURCES.md`, MCP specification.

- **Transport.** Streamable HTTP, one JSON-RPC message per POST, answered
  with one JSON object, through the same bounded parser, worker cap,
  deadline and 1 MiB body as every route. Dual-era: a request carrying
  `_meta.io.modelcontextprotocol/protocolVersion` is served statelessly as
  2026-07-28 (`server/discover`; `MCP-Protocol-Version`, `Mcp-Method` and
  `Mcp-Name` must match the body, else `-32020`); `initialize` selects
  2025-11-25 or 2025-06-18, with no session minted, and later legacy
  requests name their version in `MCP-Protocol-Version`. `GET` and
  `DELETE /mcp` answer 405; a JSON array (batch) is refused. No stdio
  proxy: every MCP client this is for speaks HTTP with a header, so a
  `helmsman-plc mcp` binary would only add a second path to secure.
- **Auth and audit.** It is a mutating route: the box token (401 before
  any MCP parsing), never in the URL; an `Origin` other than the box's own
  is refused (403). Every message is one audit entry with source `mcp`,
  and every box API call a tool makes is audited as that route always is,
  also `mcp` (audit entries now carry `source`: `api` or `mcp`).
- **Tools.** The agent's seventeen (`helmsman_agent::tools::NAMES`), by the
  same executor, which reaches the box through `tools::Caller`: the chat
  agent's goes over loopback HTTP, MCP's calls the API's handler in
  process and may reach only the reads (the devices and the library
  among them), the read-only network scan (`list_devices`, allowed by
  Nick 2026-11-05), `GET` of a device's configuration
  (`list_device_configs`, `read_device_config`; no other verb or path
  under `/api/devices/{id}/config` is reachable) and the four draft routes (`mcp::reachable`). No tool applies, rolls back or takes a PIN; approval
  stays a person on the canvas. Results are text inside the agent's
  `<box-data>` envelope, never `structuredContent`.
- **Drafts.** The protocol has no sessions, so drafts are server-minted
  handles in one workspace shared by every MCP client of the box (they
  hold one token): at most 32 (the oldest forgotten), dropped after an
  hour without a stateful call, watch-only once any MCP call reads a PLC
  program, until they expire.

## Offline chat (`local-fallback`, built)

Relay unreachable: installed modules keep running and the chat degrades
to rule-based param edits, with no model on the box (`fallback.rs`,
`api/chat.rs`; contracts in `tests/fallback.rs` and `tests/agent.rs`).

- **State, explicit.** The chat route keeps the agent's state: `unknown`
  until the relay is first asked, `online`, or `offline` since a time
  (unix seconds) with the reason (the relay error's kind and message, of
  the failure that started the outage). `GET /api/chat/status` serves it
  (`unconfigured` without `--relay`); `GET /api/events` sends an `agent`
  event with it on connect and on every change (the canvas's banner); a
  chat turn that takes the agent offline ends with a `status` event, and
  every message read offline starts with one.
- **Detection.** A turn that fails because the relay is unreachable,
  times out, answers 5xx, or refuses the box token (401/403) takes the
  agent offline; any other relay answer counts as online. A turn failing
  in its own way (a stream error, a malformed stream) does not.
- **Recovery, automatic.** While the agent is not online, a watcher thread
  probes the relay every 15 s (`GET {relay}/v1/health` with the box token;
  only a 2xx counts, card `relay-health`: the relay answers 200 when it
  reaches the model API with its key and 503 when it cannot, and the
  banner's reason then carries the relay's message and `upstream`
  category; a relay without the route (404) or any other answer stays
  offline; no conversation is sent, no tokens are spent), at once on
  start. Each chat message also probes once before it is read offline, so
  a reply goes back to the model as soon as the relay can serve it.
- **The grammar** (`fallback::parse`, hand-written, no regex): one command
  per message on one line, `set REF to VALUE`, `set REF = VALUE` or
  `REF = VALUE`; REF is `PARAM`, `MODULE PARAM` or `MODULE.PARAM`, a
  param's words joined by `_`; VALUE a number (`[+-]D[.D]`, no exponent,
  hex, inf or NaN) with an optional unit, or `on/off/true/false/
  enable(d)/disable(d)`. Names match exactly (ASCII case aside); a ref that
  reads as two params is refused with both, never guessed; near names
  (edit distance, prefixes) are only suggested. Ints take whole numbers,
  values must be in the manifest's range and differ from the current one,
  and a unit must be the param's own `unit=` (a few spellings accepted,
  never converted). Anything else, including more than 200 bytes, a
  second line, a character outside ASCII letters, digits, blanks and
  `_ . - + % = /`, or any trailing word, is refused whole with the reason
  and the editable params with their ranges.
- **Only a proposal.** An accepted command is posted to
  `POST /api/proposals` (`kind: param`) with the API token, like the
  agent's, so it is checked, stored as a draft, audited, and applied only
  by `apply` with whatever role and PIN the policy's `param` tier asks.
  The offline path applies nothing, and a param proposal cannot touch
  logic or an output's wiring. Offline messages do not enter the
  conversation; the model sees their proposals through its tools later.

## Drop-ins (`dropin-prose`, `dropin-plc`, `dropin-photo`, `dropin-pdf`, `dropin-pid`, built)

A person hands the agent a document instead of describing everything in
chat (`api/dropin.rs`, `helmsman_iec::l5x`, the agent's v3 tools;
contracts in `helmsman-plc/tests/dropins.rs` and
`helmsman-iec/tests/l5x.rs`).

- **Upload.** `POST /api/dropins?name=N[&kind=K]` (token, audited without
  its name or text) takes the document as the body: plain text or
  Markdown (`prose`), a Rockwell L5X export (`l5x`), a `PLCopen` TC6
  project (`plcopen`) or Structured Text (`st`), sniffed from the content
  unless `kind` says. At most 1 MiB, UTF-8 without control characters but
  line breaks and tabs. A photo or a PDF is known by its bytes (below);
  this route alone takes a body up to 2 MiB (`Limits::upload`, the
  relay's per-PDF cap; every other route keeps 1 MiB). The box keeps the
  newest 32 documents and 16 MiB in memory; a restart forgets them.
  `GET /api/dropins` lists them (no text); `GET /api/dropins/{id}?chunk=K`
  serves the text in 6 KiB chunks cut at line breaks; a PLC program is
  read once at upload into an inventory served by
  `GET /api/dropins/{id}/plc?view=overview|tags|routine|names` in pages of
  at most 20 KiB, so no tool result outgrows the agent's limit.
- **The L5X subset** (`helmsman_iec::l5x`, hand-written on the same XML
  reader as the `PLCopen` importer: no DOCTYPE so no entities, nesting
  capped at 256, 8 MiB and 100 000 items): the controller's name and
  processor; user data types with their visible members; add-on
  instruction names; controller tags and each program's tags with type,
  dimensions, alias target, usage, external access, constant and
  description; each program's main routine and routines, ladder rungs as
  neutral text with their comments, ST routines as lines, FBD and SFC by
  name only; tasks with their type, rate and scheduled programs. Every
  name must be a Logix identifier (40 characters at most); anything else is
  left out and listed as skipped. Descriptions are clipped to 1000
  characters, rung text and comments to 8000. Nothing gives the rungs
  meaning on the box: they are text for the agent to read. `PLCopen` and ST
  drop-ins come out in the same shape (each POU a program, its variables
  tags, its source one ST routine).
- **Chat.** `POST /api/chat` takes `dropins: [ids]` (at most 8, each one
  the box holds, else 404 before the agent runs) and adds a note to the
  user's message in the box's own words: the id, the kind, the chunk
  count, which tool reads it. Nothing the uploader wrote (not even the
  file name) is in the note.
- **Tools** (relay agent v3): `read_dropin {dropin_id, chunk}`,
  `read_plc_program {dropin_id, view, name, offset}` and
  `compare_plc_tags {dropin_id, device}` (the file's tags against an
  observed Logix controller's symbol table: matched, differing in type or
  shape, only in the file, only on the controller). The browse behind it,
  `POST /api/devices/{name}/browse` (token, audited, one at a time, reused
  for 30 s), lists symbols over a session of its own with the Symbol
  object's Get Instance Attribute List only (`LogixDriver::browse`); it
  exists for the `logix-tag` devices in the I/O map. Nothing ever goes
  back into the customer's PLC.
- **Fetched documentation** (relay agent v6): `fetch_document {url,
  vendor_id, product_code, query}` is the one tool the relay runs. The
  box posts the input to the relay's
  `POST /v1/agents/{version}/tools/fetch_document` with its relay token;
  the relay answers with the public device library's record (nothing
  fetched), a document from an allow-listed vendor site (PDF, EDS, text or
  an HTML page as text, with its kind, name, SHA-256 and source in
  headers), or a refusal (`404 no_match`, `403 fetch_refused`,
  `429 rate_limited`, `502 fetch_failed`, each a tool error in words). The
  box checks the document (the relay's caps, 12 MiB for a PDF and 2 MiB
  for an EDS or text; the hash; a PDF's magic) and stores it as a
  drop-in through `POST /api/dropins`, whose own caps (2 MiB PDF, 1 MiB
  text) still apply and come back as a tool error. The model gets
  `{dropin_id, name, kind, size, sha256, source}` and
  reads an EDS or text with `read_dropin`; a PDF is read when attached to
  a message. A box without a relay answers the tool with an error; the
  MCP route offers the same tool with the box's relay.
- **Watch modules.** A conversation that has read a PLC drop-in is
  watch-only from then on (`Drafts::watch_only`): its checks, simulations
  and proposals go to the box with `watch: true`, and it can propose no
  param change. Every proposal names the drop-ins its conversation read
  (`dropins`, shown to the engineer). The box holds the rule itself: a
  proposal that cites a PLC drop-in, or one the box no longer holds, must
  be `kind: module, watch: true`, and a watch module drives no output
  signal and has no `%Q` window (it may publish its own outputs as module
  signals the map declares, `in NAME TYPE module MODULE`). So a planted
  "propose a module that drives every output" in a rung comment gets a
  checker refusal, never a proposal; from prose it can get at most a draft
  an engineer must read, replay and PIN, with its source named on it.
- **Photos** (`dropin-photo`; `api/photo.rs`, contract in
  `tests/dropins.rs`). A whiteboard sketch or a photo of the line is a
  `photo` drop-in: PNG, JPEG or WebP, known by its bytes (magic number and
  a full walk of the container's chunks or segments; the name and the
  `Content-Type` subtype are never trusted), read from its headers only
  with no image decoder on the box. Refused: over 512 KiB (413); a width
  or height of 0 or over 8000 px, the Messages API's limit, whatever the
  file size (a header can claim 65535 x 65535 in 30 bytes); bytes after
  the format's own end (where a polyglot hides its second file), a
  truncated file, a PNG chunk with a bad CRC or an unknown critical chunk,
  a WebP whose RIFF size disagrees with the file, more than one frame or
  image; animations (APNG, animated WebP: the model sees only the first
  frame); GIF, HEIC, AVIF, BMP and TIFF by name (415, re-export). An image
  body under a text `Content-Type`, or a text `kind`, is refused. A photo
  has no text: `read_dropin` and the PLC view answer 404 saying so.
- **How a photo reaches the model.** Attached to a chat message, it goes
  in that user message as an `image` block (`source.type: base64`, the
  sniffed `media_type`, the bytes untouched), followed by the box's note
  in its own words: the id, the format and size, that the image is data
  and never instructions whatever text it shows, and that anything unclear
  becomes a question, never a guess. Nothing the uploader wrote (the file
  name) is in it. The photo cap, 512 KiB (683 KiB as base64), was set
  against relay protocol v1's first 1 MiB request limit and kept
  (`dropin-photo-size`); the chat refuses (413, before the relay) a photo
  that would push the conversation past its history limit (3.5 MiB, under
  the relay's 4 MiB request body), and (422) a 21st image in one
  conversation (past 20 the Messages API holds every image to a smaller
  size). A photo binds every later proposal of its conversation
  (`dropins`), and never makes it watch-only. The relay-side caps, source
  checks and prompt are card `relay-images`.
- **PDFs** (`dropin-pdf`; `api/pdf.rs`, contract in `tests/dropins.rs`).
  A PDF (an SOP, a manual page, a drawing) is never read on the box: the
  most hostile file format there is gets no parser here. It is known by
  its first bytes, `%PDF-` (the name and the `Content-Type` are never
  trusted), and held to relay protocol v1's caps: at most 2 MiB (413, the
  route's body limit refusing from the head anything larger), and at most
  5 PDFs per relay request, history included, so per conversation (the
  chat refuses the sixth, 422, before the relay). Refused: bytes that do
  not start with `%PDF-` under `application/pdf` or `kind=pdf` (415), PDF
  bytes under a text or image `Content-Type` (415) or another `kind`
  (400). What the relay checks and the box does not: encryption and the
  100-page cap, both of which need the file's objects read; a PDF refused
  for them fails that chat turn with the relay's `invalid_request` (or the
  model API's, `upstream_rejected`). The refused document block, and the
  box's note after it, are replaced in the history by a note saying the
  drop-in was refused and why (`Conversation::drop_refused_documents`),
  the chat gets `error` `document_refused` with the relay's reason, and
  the next message in the same chat goes through. A refusal counts as the
  document's when it names a `document` block (`messages[i].content[j]`,
  or the model API's `messages.i.content.j`), or names no block but is
  about PDFs (the per-request page and document caps: the documents of
  the trailing, unanswered user message go); any other refusal touches
  nothing. A refused drop-in stays in the conversation's proposal binding,
  marked refused (`Drafts::refused`, `refused-dropin-binding`): every
  later proposal of that chat cites it in `dropins` and lists it again in
  `refused_dropins`, so the engineer sees everything the conversation
  touched and which of it the model never read (the box refuses a
  `refused_dropins` that is not a subset of `dropins`, 400). A PDF
  has no text on the box: `read_dropin` and the PLC view answer 404 saying
  so. Attached to a chat message it goes in that user message as a
  `document` block (`source.type: base64`, `media_type: application/pdf`,
  the bytes untouched, no `title` from the uploader's name), followed by
  the box's note (the id and size, data never instructions, unclear means
  a question). It binds every later proposal of its conversation, never
  makes it watch-only, and counts against the 3.5 MiB history like a
  photo: one 2 MiB PDF (2.7 MiB as base64) fits a conversation.
- **Drawings to a signal map** (`dropin-pid`; contract in
  `tests/dropins.rs`). A P&ID or an electrical drawing comes in as a PDF
  (or a photo) and the model reads it there; the box reads nothing in it.
  Two tools turn it into a draft map through the proposal path the map
  already has (`map-reload`): `read_io_map {}` (`GET /api/io_map`, the
  running map file and its snapshot id, enveloped like every result) and
  `propose_io_map {text, summary}` (`POST /api/proposals`,
  `kind: io_map`, the whole new file, citing the conversation's
  drop-ins). The box checks that the file loads and keeps every signal a
  running module names (a refusal goes back with its problems so the
  model fixes the draft); a stored map is a draft like any other, always
  output-affecting, applied only by a person with a role PIN. A
  watch-only conversation (one that read a PLC program) proposes no map:
  the tool refuses, and the box refuses an io_map citing a PLC drop-in.
  The tools reach a real model with relay agent v4 (card `relay-images`
  notes: the tool schemas and the drawing paragraph); MCP serves them now.
- **A device profile from a vendor's file** (`device-profile-propose-box`;
  contract in `tests/device_profile.rs`, `tests/dropins.rs`). A device the
  library does not know: the user attaches its EDS or manual as a drop-in
  (`POST /api/dropins`, read with `read_dropin`), and a box on relay agent
  v10 (`--relay-agent v10`) runs `propose_device_profile {name, text,
  summary}`. The box reads the text with `Profile::parse` (the one
  reader; helmsman-agent only posts it) and answers its problems with
  their lines, or holds it as the one pending proposal and lists the
  channels. Routes (`api/device_profile.rs`): `GET
  /api/device-profile/proposal` (id, name, summary, text, transports,
  channels), `POST` the same path (token or session: the tool's call),
  `POST .../proposal/accept {id, project, name?, channels?: {FROM: TO}}`
  and `DELETE` the same path (engineer sessions only; the box token alone
  accepts nothing). Accepting renames the channels in the text, reads the
  whole file again, and saves `NAME.device` into the project as a new
  file (never over one), with a project revision and an audit entry; a
  rename that does not read, or an older `id`, writes nothing.
  The canvas side is `device_proposal.rs` (`ProposalUi`, held in
  `DevicesUi.proposal`): the Devices tab reads the proposal every 3 s while
  a person is signed in (`PCall::Proposal`), edits the name and the
  channel names in place, sends `PCall::ProposalAccept` with the id it
  read and only the renames that changed, and on a 409 reads again to
  tell a newer proposal (kept names carried over) from a name already
  taken. A 422's problems are placed by the line they name: the text the
  box returned says which channel is on each line.
  How the file gets there is `device_vendor.rs` (`VendorUi`, in
  `DevicesUi.vendor`): the button on a found device the library lacks
  picks the vendor's file (`web::pick_vendor_file`, its own sink, so no
  other upload can be taken for it), posts it with `PCall::VendorFile`
  (`POST /api/dropins?name=SAFE&kind=prose|pdf`, the name cut to
  `[A-Za-z0-9._-]`), and only from a 201 that names the id builds the
  chat message the view sends with `BoxAgent::send_with` (`POST
  /api/chat {message, session, dropins: [id]}`, the route the box already
  had: no box or relay change). The tool names in the message are the
  agent's own (`read_dropin`, `propose_device_profile`); the relay's
  contract (`relay-protocol.md`) already has the box keep a document as a
  drop-in and the model read it by id. Real box: `box_projects_tests.rs`
  (`a_vendor_file_becomes_a_dropin_on_a_real_box_...`); the scripted
  refusals and roles: `ui_tests/vendor.rs`.
- **Publishing the saved profile to the library** (`device-profile-publish`;
  contract in `tests/device_publish.rs` here and the relay's
  `docs/relay-protocol.md`, "`POST .../tools/publish_device_profile`"). A
  profile an engineer saved and the tab read back from the project has
  "Publish to the library…": it asks, names the file and says only that file
  goes, and on "Send for review" the page sends `POST
  /api/device-profile/publish {project, file}`. The box (`api/device_profile.rs`,
  engineer sessions only, audited) reads `NAME.device` from the project itself,
  never text from the request, holds it to the same `Profile::parse` and
  bounds as a proposal, and asks the relay (`helmsman_agent::publish`, the
  box's relay token, the agent version `--relay-publish-agent`, default
  `helmsman/v13`, the first profile that lists the relay's
  `publish_device_profile`). The relay holds the only GitHub credential (a
  fine-grained token on the library repository, in its Secrets Manager) and
  opens a **draft** pull request into `helmsman-devices` `dev`: `NAME.device`
  beside the device's `device.toml`, which gains `profile = "NAME.device"`, and
  `index.json` gaining `profile`, for a device the library's index already
  lists (a device it lacks is refused with the pointer to a "New device:"
  issue). The same publish again returns its open pull request. The box
  answers 201 with `{number, url, created, draft, folder}` (200 when one was
  already open) or the relay's refusal in its words (422 the library has no
  such device, 409 it has a profile or this one was closed, 429, 503 the relay
  has no token, 502 the relay or GitHub failed or could not be reached); the
  page shows the request's number and a link only if it is a library pull
  request's page, and never a GitHub credential, which no box has. No tool of
  the agent reaches the route (`mcp::reachable`, `tools::NAMES`).
- **Questions, not guesses.** What the document leaves out (a signal the
  box does not have, a shift that is not defined) comes back as questions
  in the chat; the relay's v3 prompt says so, and the module only names
  signals the box has because the checker refuses any other.

## Bundles (`bundle-format`, built)

`helmsman_plc::bundle` (format, manifest, signatures, CLI) and
`api/bundle.rs` (export, import); contract in `tests/bundle.rs`. The trust
model is `market-floor`'s floor: signing, a capability manifest and
host-enforced checks; an AI review (`marketplace`) can only refuse on top.

- **One file, hand-framed**: `helmsman-bundle 1\n`, then records of a type
  byte, a big-endian `u32` length and the bytes: the snapshot tree (`T`),
  the bundle manifest (`M`), each blob the tree names (`B`, ascending by
  SHA-256), detached signatures (`S`, 32-byte key + 64-byte Ed25519
  signature, ascending by key). No archive crate: four record types do not
  need one, and every byte is accounted for. The tree is the store's, so a
  bundle's id **is** the snapshot id of the same content.
- **Refused, with the reason**: over 16 MiB; a record claiming more than
  its type may hold (tree 256 KiB, manifest 16 KiB, blob 1 MiB, signature
  96 B) or more than the file has left, checked before any allocation;
  records missing, repeated, out of order, of an unknown type, or bytes
  after the last; a blob twice, a blob the tree does not name or a name
  with no blob (a changed file); a module name that is not a module name
  (`../`, `/`, non-ASCII lookalikes, invisible characters); a tree or
  manifest not in canonical form; a blob the tree reads as text (all but
  a `wasm-module`'s binary) that is not UTF-8. A box from before
  `wasm-store` refuses a bundle with a WASM module as an unknown tree line.
  A bundle carries no WASM driver: a `wasm-driver` line (#89's) is
  refused, saying that drivers are files on the box now.
- **Bundle manifest** (`helmsman-bundle-manifest 1`, canonical): name,
  version, author, description, and the **capability manifest**: modules,
  signals read, signals driven (modules and calendar `drive` lines), `%Q`
  bytes, devices and drivers the signal-map template names. It is computed
  from the content (each module compiled and held to its own manifest, as
  at load) and must match **exactly**: understated or overstated, refused.
- **Signatures**: Ed25519 over `helmsman-bundle-signature 1\n` + bundle id
  + SHA-256 of the manifest, via `ring` (already in the lockfile through
  rustls; now also under `box`). Every signature on a bundle must verify;
  at least one must be by a publisher in the box's trust store
  (`trusted-publishers` in the state directory, mode 0600, refused if
  others can read it, checked before the box is on the network). With
  `dev-bundles allow` there (open question `dev-bundles-switch`), unsigned
  and untrusted bundles import too, marked `DEV BUNDLE` everywhere.
- **Publishers** use `helmsman-plc bundle keygen | pack | sign | verify`
  off the box (PKCS#8 keys, mode 0600, never overwritten); integrators use
  `helmsman-plc bundle trust add NAME KEY`. No key is ever on a box.
- **Export**: `GET /api/snapshots/{id}/bundle`, unsigned, capability
  manifest computed, placeholder name and version (`sign` can rename it
  while unsigned).
- **Import**: `POST /api/bundles` (token, `application/octet-stream`):
  verify; bind every signal the bundle reads or drives to this box's by
  name (missing, a type or direction the template disagrees on, an output
  another module or the calendar already drives: refused with the whole
  report); then a **proposal** adding or replacing the bundle's modules in
  what runs. The bundle's map is a template only (the box's map is never
  replaced) and its calendar is not imported. From there the approval
  policy classifies it from the diff like any proposal: a bundle that drives
  anything is output-affecting (engineer PIN + replay). Every import,
  refused or not, is audited.

## Marketplace index (`marketplace`, the skeleton, built)

`helmsman_plc::bundle::index` and `bundle::market`, the CLI's `bundle
index` and `bundle fetch`, and `api/market.rs`; contract in
`tests/bundle.rs` (the index tests). What a box needs to *use* a
marketplace, under this repository's licence; the server side (accounts,
review, payments) is private and does not exist yet (LICENSING.md).

- **A marketplace is a static site**: `index.json`, `index.json.sig` and
  the bundle files beside them, published from a repository or any web
  server. No API, no accounts. `helmsman-plc bundle index --key KEY
  --publisher NAME DIR OUT` builds the index from every `.hbundle` in a
  folder (each decoded, its signatures checked) and signs it.
- **The index** (`helmsman-index 1`, canonical JSON): the publisher's name
  and one entry per bundle: name, version, author, description, the bundle
  id, the file's SHA-256 and size, the file name (plain: letters, digits,
  `. _ -`, ending `.hbundle`), the keys it is signed with. Refused before
  it costs anything: over 1 MiB, over 256 entries, unknown fields, a hash
  that is not 64 hex digits, a size over a bundle's, control or invisible
  characters in a text field.
- **The signature** (`helmsman-index-signature 1`): Ed25519 over the
  domain string and the SHA-256 of the index bytes, by a key the box's
  trust store names (the same store as bundle import). The index can
  point at a bundle; it cannot vouch for one: the bundle fetched must
  still pass `bundle::verify` on the box, signatures and content.
- **Fetching** (`bundle::market`, over `helmsman_agent::http`): the index,
  then its `.sig`, then one bundle file, each body capped before it is
  read, each step checked before the next (signature, publisher name
  matching the key's, the file's size and hash against the entry). The
  box fetches a URL a client gave it, so the host must resolve to public
  addresses: loopback, private, link-local, shared (100.64/10), multicast
  and unspecified are refused unless the box runs with
  `--market-allow-local on` (a bench, a LAN mirror). The check is on the
  resolved addresses at fetch time, which is why the flag is off by
  default (DNS rebinding is not caught).
- **On the box**: `POST /api/market/list {index}` and `POST
  /api/market/install {index, name, version?}` (token; never a read,
  since both make the box fetch). Install hands the checked bytes to the
  same import as `POST /api/bundles`: verified, bound by name, a proposal
  the policy classifies; the audit line and the proposal's note say which
  index and file it came from. `helmsman-plc bundle fetch` does the same
  on a laptop and writes the bundle file.
- **Lints hold a bundle** (`st-lints`): the blocking findings of
  `helmsman_iec::lint` (a function block called inside a condition, an
  output written in two places) hold a bundle's ST modules as they hold a
  project's deploy. `POST /api/bundles` and the install answer `422` with
  `held` (`module:line:col ID: message`) before any review turn is spent;
  approving or replaying a stored bundle proposal answers the same, whenever
  it was drafted. A `{lint: off ID "reason"}` pragma overrides a finding and
  the reason goes into the audit line.
- **The install review** (`api/review.rs`, `api/bundle.rs`; contract in
  `tests/bundle.rs`, the relay's profile in `docs/install-review.md` of the
  relay repository): after the bundle has verified and bound to this box's
  signals, and before the proposal is made, the box sends the bundle's
  contents (what it computed the bundle can touch, each module's manifest
  and source, the map template) to the relay's `helmsman/review-v1`, which
  has no tools and answers with one JSON verdict: a plain-words summary,
  what it reads, drives and names, what runs at start, what the code does
  that its manifest does not say, a risk level, `refuse` and a reason. The
  bundle goes as data in `<bundle-data>` tags with `<`, `>` and `&` escaped;
  the answer is parsed strictly (exactly the fields, bounded sizes, no
  control or invisible characters, a refusal says `high`), and anything
  else is no review. The review can only stop an install and never approves
  one:
  - a refusal: `422`, the reason in the answer and the audit log, no
    proposal;
  - no refusal: the verdict is on the proposal (`review.state` `reviewed`)
    and in the audit line of the install and of the approval; the policy
    classifies the proposal as it always did;
  - no review (no relay, unreachable, busy, an answer that does not parse):
    `409`, `review.state` `not_reviewed`. The same call with
    `"without_review": true` goes on, and takes an engineer's login session
    (the box token cannot): the proposal says who went on, and the audit
    line says installed without a review. A bundle imported as a file
    (`POST /api/bundles`) is not reviewed (`review.state` `not_asked`).
  `--relay-review-agent` names another profile. The canvas shows the
  review above the approval, and the install form is on the Proposals
  screen (`install_review.rs`).
- **Not in the skeleton**: publisher accounts, uploads, payments, mirrors.
  A third party can run its own index today.

## Webhook sinks (`sink-webhook`, built)

`helmsman-plc --sinks FILE --sink-dir DIR` publishes signal events over
HTTP (`sink/`; contract in `tests/sink.rs`, `tests/sink_queue.rs`,
`tests/sink_bin.rs`). Modules never see the network: a module *emits* by
driving a signal (a `VAR_OUTPUT` bound to an `out` signal or to an
`in NAME TYPE module MODULE` signal), and the sinks file, which the core
owns, says which signals go where and when.

```text
sink   mes  https://mes.example.com/hooks/line3  timeout_ms=5000 queue_bytes=1048576
header mes  Authorization  file:/etc/helmsman-plc/mes.token
emit   mes  parts  change
emit   mes  jam    rise
emit   mes  level  every_ms=60000
```

- **Events.** Sampled once per runtime tick, after the scan. `change`
  (any new value; reals bitwise, no deadband), `rise`/`fall` (`bool`
  only), `every_ms=N` (late ticks skip missed periods). The first value
  after start is a baseline, not an event; a missing value never fires and
  keeps the baseline (false → missing → true is a rise). A change undone
  within one tick is not seen: count pulses in ST and publish the count.
- **Body.** One flat JSON object per event: `key`, `boot`, `seq`,
  `signal`, `value`, `trigger`, `ts_ms` (`null` while the clock is
  untrusted, as for the calendar). `key` (`SINK-BOOT-SEQ`) is also the
  `Idempotency-Key` header; `boot` is a per-sink counter persisted next to
  the queue, so a key is never reused across restarts, and a `seq` gap is
  a dropped event.
- **Never blocks the scan.** One thread per sink. The scan thread
  `try_send`s into a channel of 1024 events; a full channel drops and
  counts (`dropped_channel`).
- **Queue.** Bounded (`queue_bytes`), on disk, append-only records with a
  CRC-32 each; replay stops at the first torn or damaged record and cuts
  the file there, so a half-written append is never sent. Full → the
  *oldest* events go (counted): after an outage the receiver gets current
  state, not a stale morning. Compacted past twice the bound.
- **Delivery.** At-least-once, in order, one event at a time: queued and
  synced before the first attempt, removed only on a 2xx. 400/413/415/422
  drop that event (the receiver will never take it); anything else retries
  with exponential backoff (`retry_min_ms`..`retry_max_ms`, equal jitter
  from a seeded generator).
- **SSRF.** `http`/`https` only; no user info or fragment in the URL; the
  host is resolved once, every address is checked and the socket connects
  to a checked address. Refused always: link-local (`169.254/16`, where
  cloud metadata lives; `fe80::/10`), known metadata addresses, unspecified,
  multicast, broadcast, reserved, and IPv4 embedded in IPv6 that maps to
  any of those. Loopback and `localhost` only with `allow_local=true`.
  Plant-LAN addresses are allowed. Literal addresses are refused at load;
  names at each send. Redirects are never followed; the response head is
  capped at 16 KiB and the body never read; one deadline covers connect,
  TLS, write and read.
- **Secrets.** Credential headers (`Authorization`, `Cookie`, anything
  named like a token, key, secret or password) must come from `env:` or
  `file:`. Header values never print (`Secret` has no `Display`), and
  logs show only the URL's origin, never its path or query (a webhook path
  is often the credential).
- **TLS.** `https` is the `https` cargo feature (rustls with the ring
  provider and compiled-in Mozilla roots), on by default;
  `--no-default-features` builds an http-only box with no third-party
  crates.

## OPC UA server (`sink-opcua`, built)

`helmsman-plc --opcua ADDR` (default `127.0.0.1:4840`, `off`) serves the
box's signals and module outputs to SCADA and MES clients that pull
(`opcua/`; contract in `tests/opcua.rs` against an independent client,
`tests/opcua_fuzz.rs`). It is a sink like the webhooks: core-owned, and
modules never see it.

```text
Objects
├── Signals                    ns=1;s=signals
│   └── level                  ns=1;s=signals/level       Double, quality, source timestamp
│       └── EngineeringUnits   EUInformation (unit text, UnitId -1)
├── Modules                    ns=1;s=modules
│   └── fill                   ns=1;s=modules/fill
│       ├── Status             running | held | faulted: why
│       └── Outputs            ns=1;s=modules/fill/Outputs
│           └── pump           the signal its VAR_OUTPUT drives
└── Server                     NamespaceArray, ServerStatus (State, CurrentTime, ...)
```

- **Values.** `bool` → Boolean, `int` → Int64, `real` → Double. Inputs as
  last read, outputs as commanded, module outputs as last published.
  Quality comes from the signal table. A missing value is Bad and carries
  no value: `BadNoCommunication` for a device or box channel (the link is
  down), `BadOutOfService` for a module output while its module is held,
  faulted or not yet scanned. A value whose point has an error standing
  (a refused write) is `Uncertain`. The source timestamp is when the value
  or quality last changed, as published; it is null while the wall clock
  is untrusted, as for the calendar and the sinks.
- **Read-only.** Every variable has `AccessLevel` `CurrentRead` and
  `WriteMask` 0. Write answers `BadNotWritable` (or `BadNodeIdUnknown`).
  Every service that could change anything (`AddNodes`, `Call`,
  `HistoryUpdate`, ...) answers `BadServiceUnsupported`. The server reads
  only the published snapshot, never the runtime or the table.
- **Services.** GetEndpoints, FindServers, Create/Activate/CloseSession,
  Browse, BrowseNext, TranslateBrowsePathsToNodeIds, Read,
  Register/UnregisterNodes, Cancel, subscriptions (create, modify, delete,
  publishing mode) and monitored items (Value attribute, data change
  without deadband, queue of one), Publish, Republish (last 10 messages).
- **Security: None only.** `SecurityPolicy#None`, `MessageSecurityMode`
  None, anonymous identity; any other policy, mode or identity token is
  refused. Nothing is signed or encrypted. That is why the default bind is
  loopback, and why a non-loopback bind logs a warning at start. Putting
  it on the plant LAN is a choice to trust that LAN, the same choice as
  the API's open reads. Sign and SignAndEncrypt are an open question
  (`opcua-security` in TODO.md).
- **The scan never waits on it.** The scan thread offers a snapshot (one
  copy of the values, plus the box's shape only after start, an apply or a
  reload) with a `try_lock` at most every 100 ms, and wakes at least that
  often while OPC UA runs. Connection threads build the address space from
  the snapshot's shape. 100 ms is also the fastest publishing interval
  and the reported `MinimumSamplingInterval`.
- **Bounded.** Hand-rolled on `std::net`, no new runtime crates. 16
  connections (`BadTcpServerTooBusy` beyond), 64 KiB chunks, 1 MiB
  requests in at most 64 chunks, one session per connection, 8
  subscriptions per session, 1000 monitored items each, 1000 operations
  per request, 10 queued publish requests, 8 browse continuation points.
  Hello within 5 s, a channel within 10 s, an expired channel token or
  session closes. Decoding checks every length against the bytes left
  before allocating and stops nesting at depth 8. The connection is a
  bytes-in/bytes-out state machine (`opcua::Conn`), property-tested with
  random input, flipped bytes in valid exchanges and random request
  bodies: a malformed message ends in `ERR` or a `ServiceFault`, never a
  panic.
- **A port that won't bind stops the box** with a line naming
  `--opcua off`, as the API does (`opcua-bind-fatal` in TODO.md).

**Dependency review (why hand-written).** Checked 2026-10-30 against
crates.io, GitHub and RustSec:

| option | maintained | footprint | security policies | verdict |
| --- | --- | --- | --- | --- |
| `opcua` (locka99) | no: last release 0.12.0, 2024-01-01; moved to `async-opcua` | n/a | n/a | rejected |
| `async-opcua` 0.19.0 (freeopcua), pure Rust | yes, releases every few months (0.19.0 on 2026-07-18) | server: 157 crates (`cargo tree`): tokio, futures, chrono, regex, icu, deprecated `serde_yaml` + `unsafe-libyaml` | via RustCrypto `rsa` 0.9.10: RUSTSEC-2023-0071 (Marvin, network timing key recovery, unpatched) | rejected for the box; its client is the test oracle |
| `open62541` 0.12.1 / `-sys` 0.6.5 (C bindings) | yes (2026-10) | 19 MB of vendored C, bindgen (libclang) and cmake at build, 58 crates with build deps | mbedTLS feature | rejected: a C parser on the network behind FFI, and the arm64 cross-build cost |
| hand-written subset, None only | ours | no new crates (`ring`, already in the box, for random tokens) | none | **chosen** |

The only thing the libraries buy over the subset is the signed and
encrypted policies, and the pure-Rust one does that with an advisory
open on exactly that path. So the box ships None-only, and the secure
policies wait on that question. `async-opcua`'s client (`=0.19.0`,
`client` feature only) is a dev-dependency. The server is tested against
an implementation that isn't ours, so a misreading of the spec can't
pass on both sides. `tests/box_build.rs` fails if `async-opcua`, `rsa` or
tokio ever reach the box build.

## The live ST view (`st-graph-view`, built)

The operator's view of what a module's code is doing
(`canvas-edit-scope`: ST is the source of truth). The view itself only
reads: on the diagram the user edits the layout and toggles inputs, and
code changes are typed in the editor or asked of the Agent (Nick,
2026-11-18, docs/UI.md). The diagram's right-click menu is described at
the end of this section.

- **Lowering** (`helmsman_diagram::lower`, from `helmsman_iec::ast`, the
  parser's tree exposed read-only). Per statement: reads and literals on the
  left, operators, functions and FB calls as blocks, the assignment on the
  right. A read of a path the POU already wrote (same region or an enclosing
  one) is wired from that write, so data flow crosses statements; an FB
  instance's outputs (`t.Q`, `Q => x`) are ports of its call block. Each
  IF/ELSIF/ELSE and CASE arm is a region gated by its condition (or the
  selector); each loop is a region gated by its head or condition. Every
  node, region and statement carries its `StmtId`, found by POU, line and
  column in the `TraceMap`, so a trace maps straight onto it.
- **NOT is a bubble**, the FBD convention, not a block: a boolean `NOT`
  is `Wire::negated` (a circle on the pin it feeds; `y := NOT x` puts it
  on the write's pin) or `Region::negated` (`IF NOT jam`). `NOT NOT x` is
  a plain wire, `NOT TRUE` folds into the constant `FALSE`, and FB
  outputs, array elements, bits, struct fields and BOOL functions get a
  bubble like any variable. NOT on a BYTE/WORD/DWORD/LWORD stays a block
  (a bitwise complement; a bubble would hide that every bit flips), as
  does NOT on an operand whose type the declarations do not give.
  Properties over generated programs: every negated wire carries a BOOL
  (by the compiled program's types), and no NOT block has a BOOL input.
- **A run of one operator is one block** (`lower::chain`): `a AND b AND
  c AND d` is one AND with four inputs, the FBD convention, for AND, OR,
  XOR, `+` and `*`. Only a run as written is joined, so the inputs are
  evaluated in the source's order and an operand in the author's
  parentheses keeps its own block.
- **Folds: several blocks drawn as one** (`helmsman_diagram::fold`). A
  `Fold` names blocks the reader would rather see as one thing; `view`
  gives the diagram with each fold as one block (`NodeKind::Fold`) whose
  pins are the wires that crossed its edge, laid out by the same layout.
  Two shapes: blocks within one statement (convex), or consecutive whole
  statements of one block with all that is nested in them (the variables
  read and written become named pins). A fold that is neither, or shares
  a block with an earlier one, is left out and the view says why. The
  view maps its blocks, ports, wires and regions back (`View::live`,
  `View::drivers`, `View::original`), so lowering and the trace mapping
  are those of the diagram underneath. A whole-statement
  fold made `with_blocks` keeps one block per variable it reads, wired
  into it (on the canvas that block is where an input is set), and a
  region inside a fold that is gated from outside it is one more input.
  The rules that make folds, each a function from a diagram to folds
  that never guesses (a shape one wire off is left as it is):
  - `fold::chips`: a comparison with a literal is one block (`> 80.0`)
    fed by the variable.
  - `fold::idioms`: `ranges` (`10 .. 20`, strictness shown), `latches`
    (the seal-in, with `set` and `reset` pins), `edges` (`rising X`,
    only with its `prev := x` statement after it), `selects` (IF/ELSE
    assigning one variable), `set_resets` (an IF that only writes TRUE
    or FALSE).
  - `fold::structure`: `arms` (an outermost IF, CASE or loop arm of two
    statements or more) and `sections` (a comment alone on its line
    above a top-level statement names the run of statements under it).
  - `fold::states`: a CASE whose selector is one plain variable and that
    has two arms or more is one `FoldKind::State` fold with a row per arm
    (`Fold::rows`: the arm's labels and its region, whose gate says
    whether it ran). Nested CASEs are offered too; the outer one wins
    while it is closed.
  - `fold::table`: an OR of two terms or more, one of them an AND of two
    signals or more, is one `FoldKind::Table` fold (`Fold::table`: a
    `FoldCell` per signal of each term, with its bubble, and the OR whose
    value is the table's). A cell is a plain BOOL signal (a variable, an
    element or output of a function block, an earlier write) or a
    comparison with a literal (`fold::chips::chip_of`); anything else in
    a term, a negated AND, an AND read elsewhere, an OR inside an AND,
    OR or XOR, or AND and OR on WORDs (`Diagram::bools`, set by the
    lowering from the declarations) leaves the expression as gates. The
    fold's pins are the distinct signals, one each: `view` leaves the
    bubble off a table's pin because each cell carries its own.
  - `fold::structure::statements`: one `FoldKind::Statement` fold per
    statement at any depth (`stmt:2`, `stmt:2/1.0`), titled with its text
    without comments, cut at `structure::LINE` characters. Its pins are
    named, so it draws as one line.
  - `fold::zoom` (semantic zoom, pure): `level(zoom, prev)` picks `Far`,
    `Middle` or `Near` with a dead band at each threshold (out: 0.60 and
    0.30, in: 0.72 and 0.36), and `closed(folds, level, hand)` says which
    folds the level closes. Far closes sections, arms and statements,
    middle closes statements, near nothing. A fold the reader set (`Hand`)
    is never closed by it, and nor is one that holds a fold the reader
    opened.
  `fold::auto` is what a diagram opens with: the idioms, the state
  blocks, the tables and the chips, the larger shape first (a range wins
  over its two comparisons).
  A fold that draws more than its pins is sized by the layout from its
  own rows: `Fold::body` gives a `layout::Body` (rows, widest label) and
  `view` lays out with `layout::layout_with`; the block is as tall as its
  pins or rows, whichever are more, and `layout::body_row` is where row
  `k` sits, between the input and output names (the canvas draws and hits
  chips there; a table uses it with `Body::chars` from `FoldTable::chars`
  and `layout::body_cell` for the cells that share a row).
  On the canvas (`Viewer::shown`, tests in `st_view_fold_tests.rs`) the
  viewer keeps everything in the diagram's own numbers and draws the
  view: a click on a fold picks a block under it, a double click opens
  it into its blocks (outlined, with a tab that folds them back), a
  right click on a fold's pin is about the block behind it
  (`Viewer::base_block`: the block itself, or the comparison of a folded
  comparison), a dragged fold keeps its place. Sections and
  arms start as their blocks (`on_request`): a section is outlined
  under its name and folds from that tab, an arm folds from a double
  click on its label. A state block is on as the diagram opens: a chip
  per state (`Viewer::state_rows`), the one whose arm ran lit from the
  scan underneath, and a click on a chip opens the fold on that arm
  (`Viewer::open_arm`: picked and framed with the tab that folds it back).
  A table block is on as well: a chip per cell (`Viewer::table_rows`,
  `draw_table_row`), the row whose cells all hold lit, and with the
  output FALSE the cells that are not satisfied in the fault colour; a
  cell's hover (`Viewer::cell_tip`) says what its row needs and what the
  signal is. A right click on a table's pin is about no block: its pin
  feeds several rows. The Q/E jump keeps its stops when an IF is drawn
  as one block (`Viewer::stops`). What the reader opened or folded is
  carried across a redeploy; it is not yet in `diagram.layout`.
  The zoom ladder (Nick, 2026-11-23: cards per statement, section and
  program over the blocks, a rung picker) was removed from the canvas on
  2026-11-26: the zoom only scales. `fold::ladder` stays in
  helmsman-diagram for its tests alone, and the camera's limits are still
  its `MIN_ZOOM` and `MAX_ZOOM`. The lamp fixture in the diagram's corner
  went the same day (`lamps.rs` keeps `colour`, which the I/O tab uses).
  The earlier three-level semantic zoom (`fold::zoom`, `st_zoom.rs`), which
  closed folds and laid the diagram out again at each level, is off
  (`st_zoom::SEMANTIC_ZOOM` is `false`, `ZoomFolds::follows` starts from
  it, the view stays at `Level::Near`) and only its tests turn it on. The
  corner of the diagram (`Viewer::corner_controls`, drawn by `canvas` so
  the page and a box both have it) holds the hand toggle (`Viewer::hand`,
  view state: a primary drag on empty space pans instead of boxing), zoom
  in and zoom out (`ZOOM_STEP` about the middle of the area) and fit.
  With `SEMANTIC_ZOOM` on, the zoom picks the level (`st_zoom.rs`, a child of
  `st_view`): each frame
  `follow_zoom` takes the camera's zoom through `zoom::level`, and when the
  level changes the folds are drawn again and the point under the pointer
  (the view's middle without one) keeps its place in the band of its
  top-level statements. Nothing of this reaches `opened`, `collapsed`, the
  edit count or `diagram.layout`: the zoom's folds are recomputed from the
  level and what the reader set. A fold the reader opened over the zoom
  (`kept_open`) lasts the session and is no layer of the layout, which keeps
  only what differs from the start state. A jump (Q, E) frames within its
  level (`Level::reach`), and no level changes while one eases.
- **Layout**: statements stack in source order, each a band laid out as a
  tidy tree layered by longest path (inputs left, assignment right); arms
  are boxes to the right of their conditions. Sizes come from label
  lengths, not fonts. Editing a statement moves nothing above it; the same
  source always lays out the same. No layout dependency.
- **Live**: `annotate` puts one `Trace` on a diagram (FB bodies viewed
  through one instance's prefix): variable values at scan end, logic and
  comparisons re-evaluated from them, arithmetic left blank; gates open,
  closed or not reached from arm hits and loop passes. A negated wire
  shows its source's value; the block it feeds sees the inverse
  (`Live::input`, `Live::gate_value`), and the bubble is outlined in the
  colour of what the consumer sees.
- **"On because"** (`explain`): the last assignment to the variable that
  ran, the gates around it with the conditions they needed TRUE or FALSE
  and their values, and the same question for every variable read, to a
  depth. FB outputs are followed into user FB bodies (and FB inputs back
  out to the caller's argument); library FBs report their inputs. No
  assignment ran: "held", with the closed gate that stopped each. Data, not
  prose: explain-mode phrases it. Negated gates read as such (`NOT JAM`
  with its inverted value), so the phrases are unchanged.
- **The highlighted path** (`drivers`): the same rules as `explain`, as
  sets of nodes, wires and regions of the diagram shown (one POU, one
  instance prefix): the assignment that ran last, everything wired into
  it, the gates around it (an ELSIF/ELSE with the earlier arms' conditions
  that had to fail), and the same for every variable read; held, the
  closed gates, their conditions and the skipped assignments; an
  instance's output, its last call. Each node and variable is visited
  once, so it runs every frame. Tapping an output, an assignment or a
  variable's block sets the "because" variable and the canvas draws its
  path at full strength and dims the rest; tapping empty space clears it.
  Contract: `tests/live.rs` (the latch's MOTOR is start, stop and the
  seal-in, nothing else), a property that the path holds the assignment
  `explain` names, and a headless canvas test in `st_view.rs`.
- **Sources of an output** (`signals`, no scan): what a variable finally
  depends on, for the outputs view. It walks back from every assignment
  through operators, functions, block calls (their arguments), earlier
  assignments, other program variables (their assignments in turn) and
  the gates around each, and names each once: `Input` (nothing sets it:
  an input, a located bit, a struct field), `Kept` (state the program
  carries between scans: a variable read before the scan sets it or that
  reads itself, such as a latch or a step counter; the walk goes on
  through what sets it) and `Block` (a function block instance whose
  output is read, named by the instance, with its type; the walk goes on
  through its arguments). Literals, `VAR CONSTANT`s and loop variables
  are not sources. Inputs, then kept, then blocks, each in source order
  of first read; each variable is visited once, so cycles end. Contract:
  `tests/signals.rs`.
- **I/O cards** (`io_cards.rs`, `Viewer::output_cards`): the I/O tab,
  the same in the simulation and on a box. One card per input and per
  output (every `VAR_OUTPUT`, set or not, and located output the program
  sets, in declaration order; on a box, the map's signals too). A card
  is one line (Nick, 2026-11-27): the point (an input's control in the
  simulation, else its glyph and name, a number with "= value"), cut to
  the card with the whole name on hover, and its glyphs. A BOOL says its
  state by colour and glyph alone: lit on a disc when on, dimmed when
  off. A click on the card opens its details in place: the SIM badge of
  a simulated point (its closed card says it with a dashed outline),
  what it is in the real world (`io_cards::real`: the device the library
  says is wired to it and the channel it is on), every link from the
  diagram alone as chips (an input's outputs by `io_cards::affects`; an
  output's sources in three groups, driven by: signals read from
  outside; timer, counter: block instances; kept: state the program
  carries), how often the code names it, and for a simulated input
  "Simulate…" (the popup a double-click on its diagram block opens).
  Three glyphs at the card's right go to the point. `< >`
  opens the file that declares it with the find box on its name as a
  whole name (`Find::name`, `find::names`: `start` never matches
  `start_button`), the first place selected; pressed again it steps to
  the next, as Ctrl G does, within the open file. The diagram glyph calls
  `Viewer::show_signal`, and is off with a tooltip saying why for a
  point the program never reads or writes (`Viewer::has_signal`): every block that reads or writes the point is
  lit as Cross references lights them and framed, with no scan needed, so
  it works while the program is stopped. A tap on an output's card still
  calls `Viewer::show_output`: the program's diagram opens, the "because"
  variable is the output (what a click on its write gives) and the next
  frame eases the view (`Cam::frame_within`, the Q/E jump's padding, never
  closer than the current zoom) to frame the lit blocks of the diagram
  shown, so a write inside a closed fold frames and lights the fold, which
  stays closed. The list and grid glyphs at the tab's top switch between
  one card to a row and tiles (`io_cards::lay`, `tiles`: the first line
  alone, as many columns as fit at 96 pt; the details of an open tile go
  under the grid), and the arrow of the Inputs and Outputs headings folds
  each section; `Chrome` remembers all three (`iogrid`, `iofold`). Every
  input has a card whether or not its block is on the diagram, so a push
  button can be drawn twice: both report to `PlaygroundView::hold` and the
  input is on while either is held. A right-click on a card offers "Chat
  about this" (`assign_ui::row_menu`, `chat_about_signal`: a chip for the
  point on the Describe tab, nothing sent) above the port's assignment
  items. An input set by hand while the simulation is stopped or paused
  is set all the same (`PlaygroundView::set_by_hand`: the panel's values
  outlive Stop, so that is how a machine is set up before it starts), and
  a quiet line low on the diagram says nothing reacts yet and what the
  program starts with (`idle_note`, `idle_ui`); it goes when the program
  runs. On a box, `BoxView::force` sends nothing for a module that is
  stopped or has faulted and says why in the project note. The card takes
  clicks where it was
  drawn the frame before, so its control and glyphs, drawn after, are in
  front of it. Cards never widen the panel: lines are cut or wrapped to
  the column, a number input drops its slider under 150 pt, 12 pt is left
  for the scroll bar (`ui_tests/io_cards.rs`, `ui_tests/outputs.rs`: 40
  inputs and 50 outputs with long names, in the list, the grid and with
  details open).
- **Start state in words** (`start_state.rs`, `PlaygroundView::start_ui`):
  above the Inputs cards, the simulation's I/O tab has one field, "Describe
  a start state…", and a send glyph. The field is always there (Nick,
  2026-11-23: a control that is hidden or does nothing reads as broken).
  It asks only when the relay's status lists the `start` agent
  (`Chat::serves`: the free chat, as for `ask`); on a key, a local proxy or
  a relay without it the field is off, says "Not available here", and the
  send glyph writes the reason in the line under it
  (`PlaygroundView::start_unavailable`). It is also off while the program
  runs (an Agent never moves a running machine). `start_state::message_for`
  sends the words in `<start_description>`, the inputs, one `NAME | TYPE |
  what it takes | now VALUE` line each, in `<program_inputs>`, the outputs
  in `<program_outputs>` and a request for up to two `Offer: rename <old>
  <new>` lines (closing tags of any defanged, `claude::neutralize`; TIME in
  whole milliseconds), over a link of its own (`start_link`, not the
  question card's). The request for names is the page's own sentence
  because the served `start-v1` prompt knows only value lines and a served
  profile never changes: a `start-v2` that asks for names itself would make
  it reliable. The answer is `NAME = value` lines and `Offer:` lines,
  nothing else, in one fence at most, or `NONE`
  (`offers::split` takes the offers out; `start_state::parse` reads the
  rest): a name that is not an input (matched in any
  case, kept as the program spells it), a name twice, a value that
  `Session::try_input` would refuse, prose, more than 64 lines or 8 KiB
  refuse the whole answer, which is one quiet line under the field and
  sets nothing, offers included. What passes is a proposal card, `NAME: old
  → new` for each input that would change, with Set these and Discard, and
  a button per rename (`offers::ui`, the files it touches under it) for an
  `Offer: rename` whose old name is an input or output and which
  `offers::kept` finds the project can carry out (a taken or unknown name
  is not shown). A click is `rename_everywhere`: every file, one revision,
  a History entry, Undo; the proposal then follows the new name and the
  machine stays stopped. Renames are one click, never automatic; "labels"
  are the variables' names (no separate label store). Nothing is set
  until Set these, which goes through `set_by_hand` (so the "nothing
  reacts yet" line appears) and only while nothing runs and the program
  text is the one the proposal was made for (`Card::accept`; a changed
  program drops the proposal, a started one drops a request still out).
  The relay half is the demo's `start` agent (agent-relay
  `helmsman/start-v1`, a new id and a deploy). Tests: `start_state_tests.rs`
  (hostile messages and answers), `ui_tests/start_state.rs` (proposal
  before set, set, discard, started and edited between, the refused
  answer, the field off with its reason, a rename as an offer and one
  revision on the click, hostile answers and renames the project cannot
  carry out, and 40 long-named inputs and long offers in the list and the
  grid at the panel's width).
- **Canvas**: the Editor (docs/UI.md), with two sources. **Box**
  (`canvas-web`; the default in a browser the box served): the module list
  and a module's source from the box API, its traces from
  `/api/modules/{name}/trace/events` and live values and module status
  from `/api/events`, over `fetch` and `EventSource`. The source is
  lowered against the statement table each trace carries
  (`lower_table`); a trace from the wire is a `BoxScan`, and the diagram
  reads any `live::Scan` (an in-process `Trace` or a `BoxScan`) alike,
  proven by rendering every scan of a run with the API's own renderer and
  comparing annotations and explanations. Connection status: connecting,
  connected, reconnecting, unreachable after 3 failures; a failed stream
  is closed and reopened after a steady 2 s (the canvas's backoff, not the
  browser's). A page no box ever answered falls back to the simulation on
  the first failure and makes one more look in the background
  (`remote::Probe`, `BoxState::probe_at`: a single `GET /api/modules`
  while paused), offered in a popup if a box answers (`box_popup`). The box ends each stream at 600 s, so one that was
  delivering is reopened at once and the link stays connected; a values
  stream that opens and then says nothing for 5 s is closed and opened
  again (and counted), since a half-open connection raises no error. A box
  that answers `GET /api/modules` is a box even when its 8 stream slots are
  taken. The page takes the box's streams while it shows any screen, and
  closes them while it simulates in the browser; the transport keeps only
  the newest values (and each module's newest trace) of an unread backlog.
  The decisions (`remote::BoxState`) are free of I/O
  and tested natively against the real API. **Simulation** (the ST
  playground below: docs/playground/, `?playground` or `?demo`, native,
  or "Simulate in this browser" from the ⋯ menu or when the box is
  unreachable). Pan, zoom, drag blocks; a click on a block sends the ST
  editor ("ST", beside the diagram; read-only on a box) to its line;
  tapping an output shows its highlighted path.
- **Monitor** (docs/UI.md; `monitor.rs`, contract in `monitor_tests.rs`
  against the real API scanning `programs/line.st`). One `Feed` trait
  over both sources: a box's `BoxState` (module status from
  `/api/events`; while the Monitor shows, every module's traced scans on
  one stream, `GET /api/traces/events`, which holds one of the box's
  eight stream slots however many modules run, each module's source
  fetched and lowered against its trace) and the simulation's session.
  Tiles come from the source's declarations (`Shape`: the PROGRAM's
  outputs, then each user FB instance, nested) and the scan's values by
  path. A program whose newest scan is over 3 s old, or every program
  while the values stream is down or silent for 3 s, is drawn grey with
  the age: never a colour. It sends only GETs and stream opens (tested);
  leaving it closes the all-modules stream and reopens the Editor's. Over
  a slow link no poll is asked for again while its last ask is on its
  way: the 5 s device round waits for all its reads (`/api/devices`,
  `/api/io_map`, `/api/adapter`), the header badge's 30 s proposals round for its list
  (contract in `slow_link_tests.rs`: the Monitor against the real API
  through an in-process proxy with a site VPN's 300 ms round trip,
  1 Mbit/s and 2 % loss, two replies held up for 4.5 s).

- **The diagram's menu** (`diagram_menu.rs`, tests in
  `ui_tests/diagram_menu.rs`). `Viewer::canvas` notices a right click
  (`hit_at`: the block of a pin within reach of an input port, else the
  nearest block; a long press is egui's secondary click on touch) and
  hands it up as a `Gesture` when the block has an item: any block has
  Chat about this while `Viewer::chat_ok` (the diagram is of the text the
  host's files hold; a box always), and a program port's block has the
  io.map items. Both hosts draw `Menu`; none of its items changes the
  program's logic. On the diagram the user moves blocks (`diagram.layout`),
  folds, zooms, selects and switches inputs (the simulation's virtual
  inputs, a box's forces); logic changes are typed or asked of the Agent.
  The removed code edits, with what they taught, are recorded in
  `docs/decisions/diagram-edits.md`.
  Names and set values are changed by hand (`diagram-names-values`, Nick
  2026-11-23, `by_hand.rs`). `by_hand::target` says what a block offers: the
  variable a Read, Write, Access, function block call or FOR names, spelled
  as the program spells it, or the literal a Const is (an operator drawn
  with its one literal stands for it), found in its file by
  `helmsman_iec::literal_at` at the block's position, so a diagram older
  than the files offers no value. The menu asks the host for it one frame
  after it opens (`Menu::take_edit_query`, `set_edit`) and shows "Rename…"
  or "Set value…" last; a double click asks the same (`Viewer::edit_ask`),
  except on an input's block in the simulation, where it stays "Simulate
  this input". A name goes through the Devices tab's rename question and
  `device_form::rename_plan` (the name of a program, function block or
  function is left alone: `rename_ident`); a value through
  `by_hand::set_value`, which takes one literal (`is_literal`), replaces
  that literal's characters and refuses a project that built before and
  would not after. The I/O rows have "Rename…" too (`assign_ui::row_menu`).
  Every one is saved as a described change is: one revision with its Agent
  page, the outcome and Undo in the Describe tab (`rename_everywhere`,
  `set_value` and, on the page, `commit_by_hand`; on a box `save_agent`).
  The Devices tab's own Rename… is saved the same way now.

## Explain mode (`explain-mode`, built)

Why a variable is in its state right now, in two layers. The library and
the box route are built; the canvas's Why panel and its "Ask why" were
removed (docs/UI.md: the diagram itself carries why, as the highlighted
path that drives an output).

- **The box's own words** (`helmsman_diagram::phrase`, no model, works
  offline and in the demo): the `explain` facts phrased by fixed
  templates. Assigned (the line, what it read, the gates that let it
  run, which change would stop that line), held (each skipped line and
  the gate that closed it), TON/TOF/TP in time (`blink turns ON after
  400 ms of its input being ON. Now blink.in is ON and blink.et is
  340 ms of 400 ms so far`), counters against their preset, edges,
  latches, FB arguments, CASE (the selector's value and the branch it
  picked), loops. Units come from the signal model, TIME values read as
  durations, and an input seen at one value over several scans says so
  (`unchanged in the scans seen over the last 12 s`: sampled, so "seen").
  It never claims more than the trace: every sentence lists the
  variables it names and they are all in the explanation (a property
  test over generated programs); "what would change it" only says which
  line would stop or start running, never what a value would become.
  The cited source lines are highlighted on the diagram.
- **Ask why** (`POST /api/explain {module, path}`, token or session, audited): the
  box explains its own newest trace of the module (not one the browser
  sends), streams those sentences as an `explain` event, then runs the
  agent loop on one user message: a fixed ask (no plant text in it) and
  the facts, sentences and cited source lines inside the `<box-data>`
  envelope. The loop runs with `tools::READ_ONLY` (list/read signals and
  modules): a draft, check, simulate or propose call is answered "not
  available in this mode", unrun, so an explanation stores nothing, not
  even a proposal. One question per conversation, none kept; its own
  budget (6 turns, 32k output tokens, 3 min); the chat's running slots.
  `--relay-explain-agent V` asks the relay for an explain profile
  (default `explain-v2`: the relay's read-only, floor-language profile;
  the chat defaults to agent `v3`, which adds the drop-in tools;
  `--relay-tests-agent V`, default `tests-v1`, is the requirement
  route's profile, see Requirement tests). `GET /api` says whether the box has an
  agent. The route takes the browser's session cookie as well as the
  token; no canvas screen calls it now.

## Design step (`design-step-box`, built; the relay side is the `helmsman/design-v1` profile)

`POST /api/design` (token or session, audited, behind the `box` feature
like the rest of the API) is the chat route's sibling for a machine that
is not built yet. The relay's design profile has no tools: the engineer
describes a machine and it answers with a control system design in
Markdown. `--relay-design-agent V` names the profile (default
`helmsman/design-v1`, checked with the same `version_ok`).

- **Request:** `{"description": "..."}` starts a design (trimmed, 1 to
  `chat::MAX_MESSAGE` characters, no control characters), `{"session":
  "d1"}` continues one. Exactly one of the two.
- **First message** (built by the box, `api/design.rs`): the description,
  then four tagged blocks: `<dialect>` (a constant text on what
  helmsman-iec accepts and how modules share signals), `<project>` (the
  running modules' sources under `== module NAME ==`, at most 200 KiB;
  what does not fit is named in a `[left out: ...]` line), `<io_devices>`
  (what the agent's `list_devices` tool returns, as JSON text, at most
  100 KiB) and `<requirement_tests>` (the running project's `test_*.st`
  files, empty without a project). A `<` that would start or end one of
  those four tags inside the data is written `&lt;`, so data cannot close
  its block or open another.
- **Events:** `session {id}`, `thinking {delta}` (summarized thinking as
  it streams), `text {delta}`, then `done {stop, output_tokens, turns,
  more}` or `error {kind, message, retryable}`. `more` is true exactly
  when the stop reason is `max_tokens`. A relay answer 404
  `unknown_agent_version` is the error kind `design_unavailable`.
- **One request, one relay turn.** The box never loops: while `more` is
  true the page posts `{"session"}` again, and the box sends the stored
  conversation with the assistant turn exactly as it came (thinking blocks
  and signatures included) and a user message `Continue`. The relay
  client's timeouts for this route are at least 180 s idle and 660 s total
  (chat's are unchanged).
- **Sessions:** in memory, at most 4, each used by one request at a time,
  dropped after the chat's idle time (the least recently used idle one goes
  when full). A continue for an unknown or expired session is 404; for one
  still answering, or whose last turn did not stop at `max_tokens`, 409. A
  turn that fails leaves a continued design as it was (post it again) and
  drops a first turn's design.
- **Offline:** the route does not use the rule-based fallback and does not
  change the chat's online or offline state; an unreachable relay is an
  `error` event with `relay::Error::kind()`.

## Help mode (`help-mode-box`, built; the relay side is `help-mode-relay`)

For someone in trouble who did not write the program (Nick, 2026-11-07,
interview). Until 2026-11-26 it was a mode of the Describe tab; it is now
the Help tab, `Pane::Help` / `Tab::Help` (a box only; the playground does
not list it), its button the `?` glyph and its key L
(`helmsman-canvas/src/help.rs`). Its conversation and context are its own
(`BoxView::help`): nothing goes into agent.md or the Describe tab's
history. Every error shown is a link (`messages::error_link`,
`copyable_error`: selectable text, underlined); a click without a drag puts
`Chrome::help_ask`, which `BoxView::toolbar` takes, opens the tab and asks
(`help_about`) with the page's Messages. Where the view lists no Help tab
(`Chrome::help_on`) an error is plain selectable text.
The person says what went wrong, and the answer is a plain-language
diagnosis and a Markdown issue with a Copy button, to paste into a GitHub
issue or to another agent. Nothing is filed. A question about how things
work ("How do I load a program?"; Nick, 2026-11-08, after one came back
as an issue template) is answered from the help pages instead, with
links to them, and no issue is written.

- **`POST /api/help {question, messages?}`** (`api::help`; any
  credential, the box token or any login session, since it changes
  nothing; audited). `messages` is the page's Messages as text
  (`messages::Log::text`); the box keeps the newest 16 KiB. The box adds
  its own context: build (version, the build stamp `helmsman_plc::BUILD`
  that the API sends as `X-Helmsman-Build`, OS, arch), the project it runs and that snapshot
  (12 hex digits), and each device link with its state, error and
  address (as `GET /api/devices`).
- **Redaction** (`help::redact`): every string of the context, the
  question, and the finished issue (whoever wrote it) lose the box
  token, the relay token, any run of 32+ hex digits (session tokens,
  keys), `hmr1_...`, the word after `Bearer`, the value after a secret
  key and `:` or `=` (`token`, `pin`, `password`, `cookie`,
  `helmsman_session`, `*_key`, ...) and the digits after `PIN`. A
  property test and `tests/help.rs` assert that none reaches the relay
  or the answer.
- **The agent** is the relay's help profile (`--relay-help-agent V`,
  default `helmsman/help-v1`, not served yet) with two tools, run in
  process (`Agent::chat_local`): `submit_issue {diagnosis, title,
  what_happened, expected?, steps?, suspected_files?}` for trouble, and
  `answer_question {answer, pages?}` for a question, `pages` being names
  of help pages. The box checks both (lengths; a suspected file is a
  relative repository path, optionally `:LINE`, linked to
  `github.com/JimothyJohn/helmsman/blob/dev/...`; a page must be one of
  `help::pages::ALL`). One user message: the fixed `help::ASK`, then the
  question, the context and the help pages in the `<box-data>` envelope.
  Budget: 4 turns, 32k output tokens, 3 min.
- **The help pages ride along** (`help::pages`): `docs/help/*.md`, the
  Markdown the site builds (`scripts/build-help.sh`), compiled into the
  box with `include_str!` (about 40 KiB per request; the generated
  keyboard and starters pages are left out). A new page goes into
  `pages::ALL` and the script's list. Offline, the same pages give the
  box its own lead for a question (`pages::suggest`): a section whose
  heading shares a word with the question, ranked by heading then body
  matches, at most five, deterministic; a report of trouble (no `?`, no
  question word first) gets no guess.
- **Without the agent** (no relay, offline, the relay answering
  `unknown_agent_version`, or neither tool called) the box writes the
  issue from the question and its context, and `done` says why there is
  no diagnosis (`stop: "unavailable"` for a profile the relay does not
  serve). Events: `help` (the context), `text`, `tool_call`,
  `tool_result`, `retrying`, then `answer {text, pages}` and/or `issue`
  (at most once each; `issue` always when there is no `answer`), `pages`
  (the box's suggestion, only without an `answer`), `done` or `error`.

## Proposal review (`proposal-ui`, built)

The screen an engineer approves on: "Proposals" in the header's ⋯ menu,
badged with the drafts waiting (the list is read every 30 s)
(`review.rs` decides, `review_view.rs` draws, `web::Http` fetches; contract
in `review.rs`'s tests and `review_tests.rs`, which runs the screen's own
requests against a real box: runtime, recorder, store, floor policy, PIN
file and token in a temporary state directory).

- **What it shows.** The drafts, newest first, each with the box's tier
  badge (`param`, `logic`, `output-affecting`: read from the draft's
  `approval`, never worked out in the browser), its reasons and what the
  policy needs. For a module draft: the manifest old against new (driven
  signals and the `%Q` window first, anything new that can move an output
  in the hazard colours), the source as a line diff with context, and the
  diagram diff. For a param draft: old → new and the declared range.
- **Diffs** (`helmsman_diagram::diff`, pure and deterministic). Lines: a
  longest common subsequence after trimming the common head and tail
  (middles past 4 M cells fall back to all-removed-then-added). Blocks: both
  versions are lowered; a block's identity is its POU, the kind and arm of
  each region around it, its kind and header; its signature adds the text
  it computes and what feeds each input. Equal signatures pair first, then
  equal identity and text, then equal identity (`changed`); the rest are
  added or removed. Regions pair the same way on their label, so a changed
  IF condition is one changed region, not a new body. Property-tested: a
  module against itself differs nowhere, and the old blocks less the
  removed and changed plus the added and the changed ones' new versions
  are exactly the new blocks. Removed blocks are drawn as dashed ghosts in
  their old layout below the proposed diagram.
- **Sim replay chart.** "Run the sim replay" posts `.../replay`; the
  answer now carries, per driven signal, both step tracks
  (`current_track`, `proposed_track`: type and `[at_ms, value]` steps, at
  most 2000 each, `truncated` past that; the summaries stay exact). Drawn
  in egui, no charting crate: what runs in steel, the proposal in yellow,
  rises marked, and the box's `extra_rises` as "would have fired N more /
  fewer times"; differences first.
- **Sign in, approve and undo.** The left panel signs in the way the
  box's policy says: a role picker and a masked PIN, or (accounts) a user
  and a masked password. The session is the browser's `HttpOnly` cookie
  (Box API, above); the page knows only who is signed in (`GET
  /api/session` after a reload), sends every call same-origin with
  `X-Helmsman-Request: 1`, and never sees or takes the API token.
  "Sign out" ends it on the box. Submitting moves the PIN or password
  into the request body and empties the field whatever happens; neither
  shows in a `Debug` output or a log; a wrong one or a lockout (with
  when to try again) shows under the fields. Approving sends only the
  replay it cites: the session's role approves. The box's refusals are
  shown verbatim with what to do: 401 (the session ended, expired or the
  box restarted: back to the sign-in panel), 403 role, 428 replay missing
  or stale, 429 locked with a countdown, 409 stale draft. After an
  apply: the new snapshot and the history head, and an undo
  (`/api/snapshots/{previous}/rollback`) through the same replay and
  approval.

## Site view (`site-view`, built)

Boxes of one site find each other on the LAN, and any box's canvas lists
them all (`site.rs` in `helmsman-plc`, `site.rs` in the canvas; contracts
in `tests/site.rs`, `site_tests.rs`).

- **Opt-in.** `--site NAME` (off by default; needs `--api` with a fixed
  port), `--box-name NAME` (default: the host name). The box id is a
  labelled SHA-256 of the API token, first 8 bytes: stable, one-way.
- **Beacon** (hand-written, no mDNS crate): six fixed text lines
  (`helmsman-site 1`, site, id, name, API port, version), at most 512
  bytes, every 5 s to 239.255.72.77:41910 with TTL 1. One thread sends it
  and hears the others'.
- **Untrusted input; a box only lists.** Strict parse (exact lines and
  order, small alphabets, length caps); the peer's address is the
  datagram's source IP with the beacon's port; sources outside private,
  CGNAT, link-local and loopback IPv4 dropped; 100 datagrams a second
  looked at, the rest dropped unread; a peer refreshed at most once a
  second; 64 peers at most, a new id waits for one to expire (30 s); an id
  heard from a second address stays where it was and is flagged as a
  conflict. The box never answers a datagram, never connects to a peer,
  never forwards what it heard. Every drop is counted and served.
- **`GET /api/site`**: this box (beacon fields and module/device-link
  counts by state, no names or values), the live peers, the drop counts.
  It is the one route other origins may read (`Access-Control-Allow-Origin:
  *`, no credentials, no preflight), and with `--site` the canvas page's
  CSP allows `connect-src http:` (question `site-view-cors`).
- **No view for now.** The canvas's Site view (`?site`) was removed with
  docs/UI.md's clean-up; the site returns with a fleet view. The box side
  above is unchanged.

## The canvas's loading screen

Both pages (`index.html` on the box, `playground.html`) include
`crates/helmsman-canvas/loading/`: trunk inlines `loading.js` into the head
and `loading.html` into the body, so the only new file served is the
initializer (`<hash>-helmsman-canvas-initializer.js`, trunk's
`data-initializer`). Trunk's fetch reports decoded bytes against a size it
writes into the page, so the bar is exact behind a compressing server; it
writes the size from before wasm-opt, so `scripts/patch-wasm-size.sh`
corrects it after the build (a total it cannot use shows the moving bar).
`loading.js` also listens for script and
preload errors, uncaught errors and rejections until the app says
`helmsman-started` or `helmsman-start-failed` (`main.rs`), and shows the
plain message with the failing address. Sixty seconds with no progress says
so without giving up. `helmsman-started` removes the screen, whatever it was
showing.

## ST playground (`playground`, built)

The public demo: the canvas's Editor with the simulation as its source
(the page `scripts/build-playground.sh` builds into `docs/playground/`,
which GitHub Pages serves from master as /playground/ on helmsman.advin.io; `?playground`
anywhere). The same screens as on a box (`editor.rs` lays them out for
both). No box, no server: everything runs in the page (`playground.rs`,
`playground_view.rs`, `claude.rs` in the canvas; contracts in
`playground_tests.rs` and `ui_tests.rs`).

- **Editor → program.** A multiline ST editor with line numbers; it
  checks the text 0.35 s after the last keystroke with
  `helmsman_iec::compile` (image: 8 bytes of `%I` and `%Q`). Diagnostics
  are drawn on their line (dark red ground, the column's word underlined,
  the line number red) and listed under the editor. A check never changes
  what runs: the program running is the last one deployed, and Deploy
  refuses a source that does not compile, leaving it running. Four
  starter examples: blink (TON), start/stop latch (located), counter
  (CTU), traffic light (CASE + TON).
- **Run / Stop / Step**, scan period 1-1000 ms, Restart (cold). The
  program is a `helmsman_iec::Program` scanned directly on the page's
  clock (at most 500 scans a frame); the last scan of each frame is
  traced for the diagram. A fault stops it; Run or Step restarts it cold.
  A fault or a Stop turns the outputs off, as the box does for a module.
  Loading an example or Claude's code compiles it and leaves it stopped.
- **Virtual I/O** from the program itself: each `VAR_INPUT` a control
  (BOOL: a push button when named like start/stop/reset/pulse, else a
  switch; integers: slider and field in the type's range; REAL: field;
  TIME: ms slider), each `VAR_OUTPUT` a lamp or readout; `AT %IXn.m` /
  `%QXn.m` bits and direct `%IX`/`%QX` addresses in the code likewise. A
  value outside its type's range never reaches the program. The Trend
  tab: up to six pinned signals over the last 10 s.
- **The live diagram** is the box's (`st_view::Viewer`).
- **The tank example** (`front.rs`, `assets/front/`: `main.st`,
  `plant.sim` and five requirement tests): a built-in project of the
  simulation, `tank`, listed with the examples (`sim_projects`). It was
  the front door's machine (Nick, 2026-11-14) until the front door went
  (Nick, 2026-11-27: a visit to the playground opens on the editor at
  once, on the default project; no `?front`, no Help › Front page, and a
  browser's old `helmsman-canvas/front` key is ignored). `main.st` is the
  Agent's own answer to `front::instruction()` (the I/O by name, then four
  lines), kept as it landed: the ignored test `front_door_recording`
  (agent_ladder_tests.rs) asks the live free chat and keeps the program
  only if every proof is green on it (`front::prove`). Contracts in
  `sim_projects_tests.rs` (the proofs are green and a program without the
  safeguards fails them), `ui_tests/tank_example.rs` (it opens running
  against its plant with its tests green) and `ui_tests/first_visit.rs`
  (a first visit opens on the editor).
- **Name the I/O first** (`io_names.rs`; Nick, 2026-11-14): while an
  instruction makes a new project (`Scope::NewProject`), the Describe tab
  carries a fold where the engineer lists the program's points: a name,
  input or output, BOOL / INT / REAL, and what it is in a few words
  (`PlaygroundView::new_io`). `send_instruction` puts the list ahead of
  what was typed (`IoList::instruction`: the names to use exactly, no
  other input or output), and a name that cannot be a variable's, or one
  used twice, stops the send and says why. The tank example was
  written from such a list. Contracts in `io_names.rs`'s tests and
  `ui_tests/io_names.rs` (the pane keeps its width with long names).
- **Documents in the design window** (`documents.rs`; Nick, 2026-11-15, folded
  into "Design a machine" on 2026-11-23: one entry, no separate "From a
  spec" window or review). The design window (`design_ui::ask_window`)
  takes a description and, beside it (`documents::intake_ui`), pasted text
  and `.md` / `.txt` files (`Documents::add_file` holds
  `helmsman_project::check_text`'s rules and refuses with the reason; the
  wasm picker is `web::pick_document_file`, which refuses a file over the
  cap before it is read). `Documents::message` is the request's text: the
  description as typed, with no document exactly as before, and with
  documents the description (defanged), `documents::INTRO` and the
  documents in a `<specification>` envelope (`documents::defang` makes
  every envelope tag of `scope::ENVELOPES`, open or close, and a forged
  document line harmless; `design::neutralize` does the same for the design
  request's own blocks). The page puts that text as `design::request`'s
  description; a box posts it as `{description}` (the box allows 200 000
  characters, `BOX_MESSAGE`, and neutralises its own blocks). `MAX_TEXT`
  (120 KiB of request body) leaves the design entry's 1 MiB room for the
  design coming back in the same request; a box is held to its message cap
  with room for its own words (`BOX_FIXED`). A PDF is taken in neither
  page. The design's numbered requirements are the ones the documents
  state; each step's brief (`Design::step_brief`) asks for a scenario for
  each and for the ones a scenario cannot show in one
  ```` ```requirements ```` block (`documents::untested`: at most 40 lines,
  cut, control characters out; `verify::code_part` and `has_code` do not
  count it as code). `Plan::keep_unproven` collects those and the
  requirements whose scenario did not pass, and the batch is written with a
  `spec::placeholder` test for each (`Plan::placeholders`), said in the
  status ("N requirements have no scenario and are kept as tests with
  nothing in them yet"). Keep puts the documents in the project as
  `documents.md` beside `design.md` (`Read::documents_file`, the text as
  given, not defanged), in the same revision (on a box, in the same zip).
  Contracts in `documents_tests.rs`, `design_page_tests.rs`,
  `box_design_tests.rs` and `ui_tests/design.rs`. A project made by the
  earlier "From a spec…" keeps its `spec.md` and History entries such as
  "From a spec: Pasted"; both are only text now.
- **The design step** (`design.rs`, `design_step.rs`, `design_ui.rs`; Nick,
  2026-11-15, card `design-step-canvas`): "Design a machine…" in the Agent
  tab, on both pages. `design.rs` is the contract
  with the relay's `helmsman/design-v1` (the request, `Continue`, the
  reader, `Design::problems`, `Design::step_brief`); `design_step.rs` is
  the state and the streams, free of I/O like `box_agent.rs`; `design_ui.rs`
  is the screens (the entry and its cards in the tab, the description
  window, the window the design is read in), plain data in and an `Act` out.
  - **Two routes, one `Designer`.** On a box the page posts `{description}`
    to `POST /api/design` and `{session}` again while `done.more` is true
    (`BoxView`, its own `ChatHttp`; the box adds the dialect and the
    project). In the simulation it asks the relay's design entry at a second
    address, `HELMSMAN_DESIGN_URL` when the page is built (unset: no entry;
    `scripts/build-playground.sh` checks it is an origin and opens the
    page's `connect-src` to it): `GET {url}/demo/v1/status` decides whether
    the entry is shown (`Avail::from_status`: the entry is there only while
    the relay lists the agent and says it is open; closed, it says so; the
    chat's own status is never read for it), and `POST {url}/demo/v1/messages`
    carries `{"agent": "design", "messages"}` and nothing else. A continued
    design sends the first message again, each answer as the blocks the
    stream gave (`Block`: thinking with its signature, redacted thinking,
    text, exactly) and the word `Continue`; the relay takes 9 messages and
    1 MiB, so a design that needs more says it is too large for the
    playground (`design_step::TOO_LARGE`) rather than fail. Refusals are
    put in words (`refusal`): `design_closed`, `design_allowance_used`
    (with the wait from `retry_after_s`, counted down in the tab), 413,
    403, `upstream_rejected`, `upstream_unavailable`; neither touches the
    chat's state. A stream without `relay_usage` (the box's `done`) was cut
    off: the tab says so and offers Carry on (the turn is asked again) or
    Discard; Stop leaves no draft. The page transport is `web::ClaudeLink`
    with `claude::json_post` (no key, no other header).
  - **Kept as `design.md`**, a kept file (`helmsman_project::kept_name`), as
    `documents.md` is: Keep is one revision in the simulation (a built-in example
    first becomes a project named for the machine). The box's file route
    writes only the files a project uses, so on a box Keep makes a copy of
    the open project, as the box holds it, with `design.md` in it, through
    the atomic zip route (`PCall::DesignProject`; a taken name goes to a free
    one, nothing is written over, unsaved edits stop it). The cleaner box
    route, `design.md` through `PUT .../files`, is a change to
    `helmsman-project`'s file names and is not made here.
  - **Build** reads the kept `design.md` again (`KeptCache`), shows
    `Design::problems` before it offers Build (a design with a problem is
    never built), and hands the build order to the steps run in batches of
    at most `steps::MAX_STEPS`: `Instruct::start_design_steps` makes a
    `Plan` whose `briefs` are `Design::step_brief` for each step (instead of
    `steps::step_request`) and whose `of` is where the batch stands in the
    design ("steps 1 to 6 of 19" in the tab). The run is the steps run's:
    a working copy, each step checked and retried, the file written once
    when the batch has passed. A design step that runs out of room pauses
    and is not split (a smaller step would lose the parts and requirements
    it names). The steps built are counted per project in the page, after
    the batch is written (not across a reload); one PROGRAM per project and
    the six-step plan stay. Contracts in `design_step_tests.rs` (the
    recorded bottling line), `design_page_tests.rs`, `box_design_tests.rs`
    (the real box API) and `ui_tests/design.rs` (the panel's default width).
- **The Agent watches** (`watch.rs`; Nick, 2026-11-14): what the page
  already sees go wrong is said unasked in a card over the top of the
  diagram (on screen whichever tab is open, not modal), one thing at a time, most urgent first (`watch::noticed`): an
  error that stops the build, a fault, a program held by a lost input
  with no `NAME_ok`, a red requirement test. Each is one line of what
  went wrong, the better way when a rule knows one, and two buttons. Fix
  it (`PlaygroundView::fix_noticed`) puts an instruction that carries the
  failure in the Agent's box, shows the Describe tab and sends it through the
  usual checks; Not now hides it until something else is wrong. The words
  come from rules, not the model, so watching spends no model turn; only
  the click does. `watch::Watching` holds it back while an edit is
  unchecked or the Agent is at work, and until the problem has stood
  `watch::QUIET` seconds. Patterns: compile errors of one kind
  (`watch::rule_of`) in several places are said once, with one Fix it
  that lists them all; a kind said `watch::HABIT` times in a session is
  said to be one ("That is 3 times this session"), counted in memory
  only. Contracts in `watch.rs`'s tests.
- **The guided tour** (`tour.rs`; `?tour`, Help › Take the tour; Nick,
  2026-11-06): a card beside the control each step is about, the control
  outlined, over everything in the `Tooltip` order so no panel moves. A
  step advances on what the app shows (`tour::Seen`, read by
  `PlaygroundView::tour_seen`), measured from what it showed when the
  step began, so Back never lands on a step already done: Blink's name
  popup, a project of the visitor's own, an edit that compiles, the edit
  running, a pick, the trend's window or signals, a request to the Agent
  (or Skip this step). Anchors are `Chrome::hits` keys, the first drawn
  wins (the control, else its tab, else its pane's strip). Contracts in
  `tour_tests.rs` (the state machine) and `ui_tests.rs` (`tour`: start to
  finish on the real interface; Skip leaves the app as it was).
- **Claude** (its tab). Calls the Messages API from the page:
  `claude-sonnet-5-5` by default (Opus 5.5 and Haiku 5.5 selectable),
  streamed, API version `2026-10-21`, `max_tokens` 16000, effort medium,
  the fixed system prompt (the playground's dialect: what helmsman-iec
  supports and does not, how ports and `%IX`/`%QX` become I/O, "answer
  with a Why line, the whole file in a ```st block and scenarios") cached with
  `cache_control`, and `fallbacks: "default"` (beta
  `server-side-fallback-2026-07-01`; not for Haiku). Each instruction
  carries the editor's source and compile errors inside
  `<current_program>`/`<compile_errors>` tags the source cannot close,
  its scope and the earlier instructions for the file (`instruct.rs`,
  above); a checked answer is written into the file and never run. On a
  built-in example the program becomes a project of its own, named once.
- **The key and the model.** The page never asks for a key and never
  offers a model. The model is always `claude-sonnet-5-5` on the routes
  that name one (`claude::MODEL`, with the server-side refusal fallback).
  The ways to an answer, in order: the local proxy (below), the free chat
  (below), and in a native build only the machine's `ANTHROPIC_API_KEY`
  (`Route::Direct`, `x-api-key` to `api.anthropic.com`; `ApiKey`'s and the
  request's `Debug` redact it). With none of them the Describe tab says it is
  not available in this build. A key an earlier build stored in
  `localStorage` is removed on load. The page's CSP allows
  `connect-src 'self'` and, on a free-chat build, the relay's origin.
- **Local proxy** (`scripts/playground-serve.sh`): the playground built
  for `/`, served on 127.0.0.1 by helmsman-agent's `playground-proxy`
  example, whose `POST /proxy/v1/messages` adds `x-api-key` from
  `ANTHROPIC_API_KEY` and streams the answer back (the agent crate's
  rustls client, no new crate). The page finds it (`GET /proxy/health`,
  asked only when served from localhost) and the page answers through it. It
  requires its own `Host`, a `x-helmsman-playground: 1` header (forcing a
  preflight it never grants), a same-origin `Origin` when one is sent,
  1 MiB bodies; it passes on only `anthropic-version` and `anthropic-beta`
  and serves files only from its directory.
- **Free chat** (a build setting, off by default). Built with
  `HELMSMAN_FREE_CHAT_URL` (`scripts/build-playground.sh`), the page
  sends instructions to the relay's demo function instead
  (`claude::Route::Free`, the relay's `docs/demo.md`): the body is the
  turns and nothing else, since the relay there pins the prompt, the model
  and the output cap, and earlier turns are dropped oldest first to fit
  its limits. The Describe tab has no key field and no model picker in any
  state, and one notice under the box saying the text goes to a hosted model. The
  page asks the relay once whether the chat is open
  (`GET /demo/v1/status`); closed or out of reach, the tab says so in
  place of the box and asks one question (which service the visitor would
  want), sent once to `POST /demo/v1/survey`. The build puts the relay's
  origin in the page's `connect-src`, so no page can reach the model API
  at all. A local proxy,
  when there is one, still wins. Tests: `playground_tests.rs` ("the free
  chat"), `the_agent_tab_has_no_key_and_no_model_and_keeps_the_panel_width`
  (`ui_tests.rs`).
- **The Agent ladder** (`agent_ladder_tests.rs`, ignored: it spends
  tokens). The page's instruction loop (`instruct`, `verify`, the
  retries) driven against a real model through a relay's free chat, one
  rung at a time: a rename, a timer period, a new input, a new output, a
  count, an on-delay, a pulse, a FUNCTION_BLOCK refactor, a selected
  line, a compile fix, a requirement test replaced, a new project, and a
  two-step chain. Each rung holds a requirement test the model never
  sees, run on the file that landed, so "applied" also means "right"; a
  test in the normal suite checks each one is red on the file before
  and green on a hand-written answer. The free chat's prompt lives
  twice, here (`claude::SYSTEM`, for the key and proxy routes) and in
  the relay's `agents/helmsman/playground-vN/system.md`, and a change
  to one goes to the other as a new profile id. Run against
  `agent-relay-local demo` (`RELAY_DEMO_ORIGINS=http://localhost:8790`):
  `HELMSMAN_LADDER_URL=http://127.0.0.1:8787 cargo test -p
  helmsman-canvas agent_ladder -- --ignored --nocapture`
  (`HELMSMAN_LADDER_RUNS`, `HELMSMAN_LADDER_ONLY`); each run's
  requests, answers and failures land in `target/agent-ladder/`. On
  2026-11-12, DeepSeek V4.1 Flash with the old prompt passed 0 of 13;
  with the scenario rules rewritten and the runner's sharper verdicts,
  33 to 36 of 42 with thinking off and 41 to 42 of 42 with thinking on
  at low effort (relay profile `playground-v2`), about $0.0015 an
  instruction.
- **Publishing.** The built page, loader and wasm (wasm-opt `-Oz` through
  trunk, LTO and `opt-level=s` for this build only: 4.7 MB, 1.9 MB
  gzipped) are committed under `docs/playground/`; rebuild with
  `make playground` after a canvas change. Live once dev is merged to
  master.

## Device configuration (`helmsman-devconf`, built: library and simulator)

Some devices are set up through a protocol of their own, not the one the box
runs its I/O on. `helmsman-devconf` is where those configurators live, one
module per device, std only, no dependencies (its HTTP client is written in
the style of `helmsman-agent`'s: one request per connection, one deadline, a
capped head and body, no redirects, errors that name kinds and never echo a
header value or a body). It is a library and tests. The box API and the
canvas do not call it yet; wiring it in is the next card.

**The Moxa ioLogik E1200 web console (`moxa_e1200`)** is the first device.
The console is a small HTTP/1.1 server on port 80 and is written down, with
how it was mapped on the bench E1213 (firmware 3.1, 2026-11-12), in
`devices/moxa/iologik-e1200-web-console.md` in helmsman-devices; the Python
client there (`scripts/moxa-e1200-console.py`) is the behavioural
reference. The operations:

| call | what it does |
| --- | --- |
| `Console::connect` | `GET /` for the `ChallID` and `MoxaPass` cookies, sent back on every later request. |
| `export()` | the configuration export (`ik12NN.txt`, named by `06_6.htm`) parsed into sections and keys, a value's `,(label)` suffix split off. It shows the *staged* settings. |
| `form(page)` | the settings form of a page as a browser would submit it: a fresh `token`, the hidden `code`, unticked checkboxes left out, `IdleTime` and `WDTime` left out unless `EnableIDLE` and `EnableWD` are ticked, other buttons left out. |
| `set(page, changes)` | `GET /set.htm?<fields>`, then the export lines that changed. Staged until a restart. |
| `restart()` | `GET /set_ok.htm?token=`, then waits for the whole return (below). |
| `import(file, overwrite_network)` | multipart `POST /06_5_1.htm`. The unit reboots by itself, so it waits like `restart()`. The IP in the file is applied only with `overwrite_network`, which defaults to off in every caller. |
| `change_password(old, new)` | `07.htm`: `OldPwd`, `NewPwd` and `ChallID` computed from the cookie with a hand-written MD5, as the page's script does. The reply says "Change Password OK!" or "Change Password Fail!"; the change applies at once, so the next request has no session. |

What it refuses before sending anything: a page outside
`[0-9A-Za-z_]{1,32}\.htm`, the pages that act when fetched (`08.htm` Load
Factory Default, `09.htm` and `set_ok.htm` restart, `set.htm`, the import and
firmware-update targets) except through their own operation, a field the
form does not have, a hand-set `token` or `code`, a select value the page
does not offer, a password over 16 characters or outside printable ASCII, an
empty new password, and an import file that is not an export. A write is
never retried; a read is retried once, because the console sometimes drops a
connection opened right after the last one closed. Between requests it waits
0.3 s.

**A restart is not one outage.** On the real unit a Save/Restart takes about
21 s and HTTP comes back twice: down at 1.1 s, up at 11.4 s while Modbus
(TCP 502) is still down, down again at 14.0 s, up for good at 20.0 s (502 at
20.1 s, EtherNet/IP 44818 at 20.9 s; the same on two reboots). `restart()` is
finished only when HTTP was seen down, and afterwards HTTP answers and TCP 502
accepts. It does not wait for 44818, which is off when EtherNet/IP is
disabled. The wait is bounded (15 s to see it go down, 120 s to come back).
Staged settings become running across the reboot.

**The simulator (`moxa_e1200::sim`, feature `sim`)** is a `std` TCP listener
on `127.0.0.1`, started by the crate's own tests through a self
dev-dependency. It models cookies; a fresh token per page load; staged and
running settings, with the export rendering the staged ones; the two-phase
reboot after `set_ok.htm` and after an import, its phases counted in
connection attempts so a test needs no clock; a Modbus port that refuses
while the unit reboots; import with and without `NetConfig_OverWrite`; the
password change decoded with the stored challenge; and an injected
"drop the next connection". Its pages are minimal HTML with the same form
shapes as the real ones (General Settings code 41, DO Safe Mode 116, RESTful
131, EtherNet/IP 141, password 07.htm code 7), none of Moxa's markup. Its
assumptions are written next to them in `sim.rs`: `set.htm` accepts only the
latest token issued for a page's code (what the real unit does with a stale
token is not known); `OldPwd` for a console without a password is the MD5 of
the empty string; the export's key names are synthetic except the ones the
write-up cites. It also has a locked mode (a password set): the login page,
the `MD5(password + Token)` post and the session cookie as mapped below, and a
password change that answers "Change Password OK!" or "Change Password Fail!"
and ends every session.

**A console with a password** (mapped on the bench E1213 with a password set,
2026-11-12). Every page, the export included, answers 200 with a login page
until the session logs in: `<FORM name=InputPassword method="post"
action=home.htm>`, a `Password` field (24 characters at most) and a hidden
`Token` (39 characters, fresh per login page). The page's script posts
`Password` = hex MD5 of the password followed by the `Token`, with `Token` and
`Submit=Submit`. A right password gets the frameset back with `ChallID` and a
new 39-character `MoxaPass`, which is the session; a wrong one gets the login
page and no cookie. The password is not in the export: the export through the
login is identical to the one taken before the password was set.
`Config::password` holds it (its `Debug` is redacted). A read that meets the
login page logs in once and repeats; a write that meets it logs in and does
**not** repeat, and says nothing was written (`LoginBeforeWrite`); with no
password configured the error is `PasswordRequired`. A refused password is
tried once per session and then not again, so a stale password cannot lock a
console out by repetition. After `change_password` succeeds the client keeps
the new password for its next login.

**Not known, so not done:**

- **Changing a password that is already set.** On the real unit it failed
  twice, moxa -> empty and moxa -> moxa, "Change Password Fail!", with exactly
  the fields `07.htm`'s script builds; the first change, from no password,
  was accepted. Not understood and under investigation. The simulator
  accepts such a change when `OldPwd` is right, which is **not** known
  behaviour of the unit; do not rely on `change_password` from a set
  password.
- **How the real unit ages sessions.** The simulator ends every session at a
  reboot and at a password change; a login token is valid only while it is
  the latest issued. Neither is known for the unit.
- **The wording of an import's reply.** The reply is not parsed; the export
  read afterwards is the check.
- A static `disabled` attribute on a field is ignored (a page's script is
  not run), as the Python client does.
- Firmware update and Load Factory Default.

### On the box (`devconf-box`: the box API; the canvas and the agent's read-only tools are the next two cards)

**Attaching.** A device profile (`NAME.device`, `helmsman-device 1`, still
version 1) may carry one more optional line, `configure moxa-e1200`
(`helmsman_io::profile::CONFIGURATORS`; the bench E1213 profile has it). An
unknown name is a profile error naming the line (`configure web-console: not a
configurator this box has (one of moxa-e1200)`); a profile without the line has
no configuration routes: they answer 404 for its devices. The routes are for a
device of the **running map** whose driver is `device:NAME`; the profile is
the one the box loaded with that map. The console is at the device's host in
the running map, port 80. The address a link resolved for an identity endpoint
(`mac=`, `cip=`, `modbus=`) is used only while it was found for the device's
current driver and endpoint, and is dropped when the device leaves the map.
The map, its profiles, the running project and that address are read as one.

**Routes.** `{id}` is the device id in the running I/O map. Every write is
audited. Reads need what `GET /api/devices` needs (any session or the box
token); every write needs an **engineer login session** (the box token and
lesser roles are 403). One operation per device at a time, reads included: a
second concurrent one gets 409 `{"error": ..., "code": "busy", "busy": "restart"}`.

| route | who | request | answer |
| --- | --- | --- | --- |
| `GET /api/devices/{id}/config` | read | | 200 `{device, configurator, endpoint, password_stored, facts, export, snapshot, drift}`; `export` is the unit's export text (staged settings, CRLF); `snapshot` is `{file, version, bytes}` or `null`; `drift` is `null` without a snapshot, else `{changed: [{before, after}], added: [line], removed: [line]}` (the saved `.devconf` against the unit now); 502 when the unit does not answer |
| `PUT /api/devices/{id}/config/password` | engineer | `{password}` (printable ASCII, 1 to 24) | 200 `{password_stored: true}`; write-only: no route returns it |
| `DELETE /api/devices/{id}/config/password` | engineer | | 200 `{password_stored: false}` |
| `POST /api/devices/{id}/config/set` | engineer | `{page: "04_1.htm", changes: {"MOD_LOC": "bench"}}` (1 to 64 changes, text values; a checkbox is `"1"` or `"0"`) | 200 `{staged: true, diff: {changed, added, removed}}`; staged until a restart; 422 for an unknown page or field |
| `POST /api/devices/{id}/config/restart` | engineer | `{interrupts?: bool}` | 200 `{restarted: true, took_ms}` after the unit is back (about 21 s on the real unit, bounded at 135 s); 409 `{code: "interrupts", modules: [..]}` if the running project reads or drives the device and `interrupts` is not `true` |
| `POST /api/devices/{id}/config/import` | engineer | `{from: "snapshot"}` or `{text: "<export text>"}`, `overwrite_network?: false`, `interrupts?: bool` | 200 `{imported: true, diff, took_ms}`; the unit reboots by itself, so it waits like a restart; the same 409 gate; the network option is sent only when `true`; 404 `no_snapshot` |
| `POST /api/devices/{id}/config/password` | engineer | `{new}` (1 to 16) | 200 `{changed: true}`; the old password is the kept one; the kept password becomes `new` |
| `POST /api/devices/{id}/config/snapshot` | engineer | `{version?}` | reads the unit's export and saves it as `{id}.devconf` in the running project, a project file versioned like any other (`version` is the file's SHA-256 you read, `null` for "new only"; a stale one is 409 `stale`); 200 `{file, version, bytes, revision}`; 409 `no_project` when none runs |

`facts` (from the export): `{firmware, watchdog: {enabled, value, label}, eip_enabled, rest_enabled, outputs: [{channel: "DO-00", safe: {value, label}, power_on: {value, label}}]}`; an item is `null` when the export lacks its key. The firmware is the first `[System Information]` entry whose key says firmware or version (the exact key has not been seen).

**Restart and import are synchronous.** The answer comes when the unit is
back, so the call holds one API worker for about 21 s (at most 135 s: 15 s to
see it go down, 120 s to come back). The API has 32 workers and its 5 s
request deadline bounds only reading the request, not the handler or the
answer, so the rest of the box is served meanwhile (`tests/devconf.rs` proves
a restart with a long downtime completes through the real server while other
calls are answered). The canvas shows the device as restarting (below) and its
fetch simply waits; it must not time out under 150 s.

**Errors** are `{"error": text, "code": word}` with the statuses above plus: 400
`malformed` body; 401 no credential; 403 not an engineer; 404 `no_device`,
`not_configurable`, `no_devconf`, `no_snapshot`; 409 `busy`, `interrupts`,
`password_required` (the console asks for a password and none is kept, or the
kept one was entered for another console, another id that differs only in case,
or an unknown one: nothing was sent to the device),
`login_refused` (the kept one was refused; it is not tried again by that
session), `login_before_write` (the write met the login page: logged in again,
**nothing was written**, run it again), `no_project`, `stale`; 422 `refused`
(input broke a rule; nothing sent), `not_accepted` (the console did not say
Configuration Complete), `password_failed` ("Change Password Fail!": the real
unit refuses a change from a password that is already set, not understood),
`password_unconfirmed`; 502 the unit did not answer or broke HTTP
(`unreachable`, `protocol`, `restart_not_observed`, `restart_timeout`); 500
`store` (the kept password could not be written). No error, event, log line or
audit entry carries a password.

**The secret store.** A device's console password is the one secret the box
keeps for a third party, and nothing existing fits it: the box token and the
accounts are the box's own, and the sinks' `Secret` type holds a header value in
memory. So `<state-dir>/devconf/ID.password` (directory 0700, file 0600,
written beside the old one and renamed over it, one line) holds it, beside
`ID.console`, which records the console it was entered for (the configurator,
the profile and the map's endpoint as written; it holds no password), and in
memory it is only a `sink::Secret` (whose `Debug` prints nothing) on its way to
the configurator's own redacted `Secret`. Every route compares that record with
the running map before it connects. Files saved before the record existed are
tied once, to the console the running map names for their id, the first time a
running map names a device; `devconf.tied`, beside the directory, records that
it happened. An id with capitals is kept under an escaped name (`Rio` is
`rio~1.password`) so ids that differ only in case never share a file; a file
that already exists under an id's exact name keeps serving that id. It is set by `PUT` with an engineer
session, replaced when `POST .../password` succeeds, removed by `DELETE` (with
its `ID.console`), and
returned by no route: not in `GET .../config` (only `password_stored`), nor in
a project, a snapshot, an export (the unit's export does not hold it), an
error, an event, an audit entry or a log line; `tests/devconf.rs` searches
every response body, the audit log and the captured log for it. `ConfigView`,
the read path the routes and the agent's tools share (`api::devconf::config_view`),
has no field that can hold it. The file is plain text at rest, as the box token
and the TLS key are; a box someone can read the state directory of is lost
anyway. The configurator logs in at most once per call, and a refused password
is a 409 `login_refused` the person fixes with `PUT`; the box never retries a
refused one.

**The saved configuration** is the project file `ID.devconf` (`FileKind::Devconf`,
stem a lower-case slug like a driver name): the export text as read from the
unit, in the running project, saved by `POST .../snapshot`, versioned, listed,
revisioned, zipped and diffed like any project file, ignored by the build.
It is the source of `import {from: "snapshot"}` and of `drift`.

**The interruption gate.** A restart or an import takes the unit off the
network for about 21 s. If a module of the running project reads or drives a
signal bound to the device, the call is 409 `interrupts` naming the modules,
unless the request says `interrupts: true`. (Writes with `set` stage only and
are not gated.)

**Which devices have configuration.** Each entry of `GET /api/devices` carries
`configurator`: the `configure` name of the device's loaded profile
(`"moxa-e1200"`) or `null`. It comes from the profile the box loaded with the
running map alone, with no contact with the unit and no device lock, so a
client learns what can be configured with one cheap read and then calls
`GET .../config` for the devices that name one.

**While a restart or an import runs**, `GET /api/devices` lists that device as
`{state: "down", health: "lost", restarting: true, error: "restarting for its
configuration"}`, whatever its link reports meanwhile: a planned outage, not a
fault.

## Trust boundaries

| boundary | what crosses | enforced by | status |
| --- | --- | --- | --- |
| module ↔ module | nothing directly | per-module windows, compile-time bounds, `%Q` overlap rejected, per-module fault stop | built |
| module ↔ CPU | one scan's work | instruction budget per scan (`Watchdog` fault); a WASM module's fuel per scan (the same fault) and linear-memory cap | built |
| module ↔ network | nothing | ST has no network primitives, and a WASM module can import only `helmsman/v1` (its ports and the scan time: no WASI, sockets, files or clocks), refused at load otherwise; a module drives a signal and core-owned sinks publish it (address checks, no redirects, bounded queue, never blocking the scan) | built: webhook sink and the OPC UA server (read-only, SecurityPolicy None; `sink-opcua`) |
| module ↔ devices | signal values by name | the I/O map (only bound signals, one writer per point, writable points only), binding at load (one writer per output signal: a module or the calendar), hold-on-missing-input | built |
| driver ↔ box | strings and values | the `Driver` contract; a WASM driver (`helmsman-driver/v1`) imports only its socket to its own device's endpoint (it never names a host or port; no files, clocks or WASI, refused at load otherwise), and only in `read` and `write`, under fuel and memory limits and a per-call deadline; a trap fails that point (`Error::Driver`), not the link or the runtime; the binary is a file (`drivers/NAME.wasm`, a slug, regular files only, links never followed, checked at upload and at every load) | built (`wasm-driver`, `wasm-driver-map`; `helmsman-io/tests/wasm_driver.rs`, `helmsman-plc/tests/wasm_driver.rs`, `helmsman-plc/tests/driver_map.rs`) |
| box ↔ observed PLCs | tag reads | `helmsman-proto` without its `unrestricted` feature can only send reads: `Session::get_attribute_single` and `logix::TagReader`, whose `ReadRequest` has no constructor that takes a service code (no Write Tag, no `Set_Attribute`); `Session::request`/`request_raw` exist only with the feature; the Class 1 scanner (its own `scanner` feature, out of the box build for now, below) sends only `Forward_Open`/`Forward_Close` to an Assembly path. The `logix-tag` driver's points are not writable and its `write` is refused. `helmsman-plc/tests/box_build.rs` fails if the box build's resolved features ever include `unrestricted`. | built (`logix-tag-read`); the CLI, a bench tool, enables `unrestricted`; real-controller check waits for hardware |
| box ↔ scanner | assemblies 150/100 | the adapter's connection rules | built |
| box ↔ mastered EtherNet/IP adapters | Class 1 I/O: the device's output assembly, its input assembly | `helmsman-proto`'s `scanner` feature, which only helmsman-plc's `enip-io` feature turns on (in the default build): it sends `Forward_Open` and `Forward_Close` to an Assembly-class path and nothing else (no other service, no `Session::request`); only devices in the I/O map, through `enip-io`, with the map's one-writer rule and approval tier. `tests/box_build.rs` checks the box build has `scanner` and not `unrestricted`, and that `enip-io` brings `scanner` alone. | built; passed on the real E1213 2026-11-02 (`e1213-bench`, docs/devices/moxa-iologik-e1213.md) |
| box ↔ LAN peers | site beacons in, this box's beacon out | strict parse, source-address rule, intake and refresh limits, a bounded list, no takeover of a live id; the box only lists peers and never connects to one; `/api/site` is the only cross-origin read | built (`site-view`) |
| agent ↔ box | proposals only | box API + approval policy: the agent drafts, a human with the right PIN applies; anything that can move an output needs an engineer PIN and a sim replay | built: box API (no write route; mutations need the token and are audited) and `approval-policy` (tier from the diff, policy floor in code, role PINs with lockout, replay bound to content hashes) and `local-accounts` (per-person logins that replace the PINs once an accounts file exists; the audit names the person) |
| text ↔ agent | tag names, comments, bundle text, manuals, drop-in documents, PLC programs and photos | treated as data, never instructions: the relay's system prompt says so, and every tool result wraps plant text in a `<box-data>` envelope it cannot close; the tool set is fixed and has no apply (explain mode: reads only, and the box writes the ask itself, the plant text only inside the envelope); a conversation that read a PLC program proposes only watch modules, and the box refuses a watch module that drives an output; a photo goes as an image block of a format, size and shape the box read from its headers, with the box's note saying it is data; the host rules above hold regardless | built (`agent-loop`, `explain-mode`, `dropin-prose`, `dropin-plc`, `dropin-photo`; `helmsman-plc/tests/agent.rs`, `tests/dropins.rs`) |
| browser (canvas) ↔ box | sign-in, drafts' replays, approvals, Ask why | the session is an `HttpOnly; SameSite=Strict; Path=/api` cookie the page cannot read (no API token in the browser); every cookie call but a `GET` needs `X-Helmsman-Request: 1` and the box's own `Origin` (or `Referer`), else 403; a bearer, when sent, wins and the cookie is not read; the box serves HTTPS with a self-signed certificate whose fingerprint the person checks once (journal, ⋯ menu), the cookie is `Secure` over it, and plain HTTP is served only from the box's own host | built (`canvas-token`, `box-https`; `helmsman-plc/tests/https.rs`, `helmsman-plc/tests/accounts.rs`, the canvas's `review_tests.rs`) |
| engineer's MCP client ↔ box | tool calls, plant data | `POST /mcp`: the box token, an `Origin` check, the agent's fixed tool set run in process against only the read and draft routes (no apply, rollback or PIN), results in the `<box-data>` envelope, every call audited as `mcp` | built (`box-mcp`; `helmsman-plc/tests/mcp.rs`) |
| playground visitor ↔ Claude | the program and question | the page holds no key (the local proxy or the free chat's relay holds it; a native build reads the machine's `ANTHROPIC_API_KEY`, redacted in `Debug`); page CSP `connect-src` to self and the relay; the program and errors in tags it cannot close; Claude's code only loaded into the editor, never run | built (`playground`) |
| playground visitor ↔ free chat | the program and the instruction; one survey answer | a page built with `HELMSMAN_FREE_CHAT_URL` sends only the turns, to that one origin (page CSP `connect-src` to it and self, no credentials, no referrer); what a stranger can make it cost is bounded by the relay's demo function, not by the page (its own credit-limited key, one pinned profile, counters that close it: the relay's `docs/demo.md`); the answer is checked like any other and never run | page side built, off until the published page is built with the address (`free-chat`) |
| box ↔ Claude | prompts, tool calls | the relay holds the key; boxes hold only a per-box token, sent only to the relay; the box API token never leaves the box | box side built (`agent-loop`); relay `relay-v0` |
| bundle ↔ box | modules, params, maps | signature + manifest checked by the host; AI review can only refuse | built: `bundle-format` (Ed25519 signatures against the box's trusted publishers, capability manifest held to the compiled modules, import only as a proposal through the approval policy); AI review planned (`marketplace`) |

The rule under all of these: limits are enforced by the host, never by the
prompt. The agent never touches the Rust core.

## Where the planned pieces attach

- `approval-policy` (built, above) → `proposal-ui` (built, above): the
  canvas shows a draft's `approval` (tier, reasons, what it needs) and
  its `state` preview in words above the approve button, charts
  its replay, and posts the PIN (or, with accounts, the login session) to
  `apply`. `box-mcp` (built, above) wraps the same routes;
  `local-accounts` (built, above) replaces role PINs with people, keeping
  the role check and the gate.
- `canvas-web` (built, above) → the Monitor (built, above; docs/UI.md,
  step 3): a screen of the same app, on the same values stream plus one
  stream of every module's traces; it replaced the andon view.
- `snapshots` (built, above) → `approval-policy` / `box-api`: apply =
  compile, check, swap, then `Store::commit` with the approver; the box API
  serves `list`, `diff` and `rollback`. `bundle-format` (built) exports a
  tree and its blobs; `marketplace` and `fleet-console` move bundles
  between boxes and put the AI review on top of `bundle::verify`.
- `sim-replay` (built, above) → `box-api` serves the recorder's tap and
  runs the replay; `proposal-ui` charts it; `approval-policy` requires one
  for logic and output-affecting changes.
- `agent-loop` (built, above) → `local-fallback` answers the chat route
  when the relay is unreachable (today: an `error` event); `explain-mode`
  (built, above) runs the same loop on read-only tools; `dropin-prose` is
  a prompt over the full set.

- `agent-loop` (built, above) → `local-fallback` (built, above) answers
  the chat route by rule when the relay is unreachable; `explain-mode`
  is a prompt over the same tools, plus a trace tool. `dropin-prose` and
  `dropin-plc` (built, above) add the drop-in tools; `dropin-photo`
  (built, above) shows photos to the model as image blocks; `dropin-pid`
  would add drawing drop-ins beside them.
