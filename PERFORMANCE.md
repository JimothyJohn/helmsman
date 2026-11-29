# How big a machine can one Skipper run?

> **Saturday 2026-11-28, overnight: a local Fable session on the Studio,
> with the bench.** It has to measure on the Skipper itself, so it is not a
> cloud run. Nick starts it around 21:00 CT (a reminder fires then). In
> tmux on the Studio: `cd ~/github/helmsman && claude --model
> claude-fable-5-2`, then paste: *Work the TODO card `node-capacity`: read
> PERFORMANCE.md and follow its section "Brief for the Saturday run".* It
> appends "The plan" to this file, adds the build cards under
> `node-capacity` in TODO.md, and opens a DRAFT pull request into `dev` by
> Sunday morning.

A problem statement, written 2026-11-26 from a question of Nick's: "How many
devices could this unit realistically run? Are we talking about 16 servo
axes with 32 sensors and 25 valves? Where's the realistic ceiling? Is it the
program?" It is meant for a strategist (Fable) to read cold and propose a
solution; the TODO card is `node-capacity`. Everything below is cited to
the code at 429a0fcc (dev) or to docs/EDGE.md, and the last section names
what nobody has measured.

## The question to answer

1. **Where is the ceiling of one Skipper today**, in the terms a machine
   builder uses (axes, sensors, valves, program size), and which limit
   binds first for a realistic machine?
2. **What should the ceiling be**, and what is the cheapest sequence of
   changes that gets there without breaking the node's guarantees (below)?
3. **When the answer is "more than one node" or "a box"**, what is the
   rule a builder follows to split a machine, and what is missing for that
   split to work (cross-node signals, handoffs, the canvas)?

A good answer is a short ranked plan: each change, what it buys in axes or
points or program lines, what it costs (RAM, flash, compatibility, safety),
how it is proven on the bench, and the order. It may argue the target
machine below is the wrong target.

## The target machine (Nick's example)

16 servo axes, 32 discrete sensors, 25 valves, one program sequencing them.
Assume what the bench has: each axis is a networked integrated drive like
the Novanta MDrive (one EtherNet/IP device an axis), the sensors on remote
I/O blocks, the valves on one fieldbus valve terminal. The MDrive's
library profile maps `position`, `error-code` and the moving bit in, and
`max-velocity`, `enable`, `run-current` and `slew` out
(docs/devices/novanta-mdrive.md): about 7 points an axis. Its assemblies are
16 bytes in and 36 out (4 of them the run/idle header).

## What a Skipper is

The node board (Waveshare ESP32-P4-ETH on the bench; node-p4-poe in
the `skipper` repo, our own board) has **no field I/O**: no expansion
header, every spare GPIO unconnected. Every device is on Ethernet, so
capacity is a firmware and network question. The node powers nothing in
the field. It runs one ST program on a fixed scan (10 ms on the bench) and
moves a process image to and from its devices over Modbus TCP and
EtherNet/IP Class 1 (docs/EDGE.md, "Sixteen devices on one node").

## The limits as they stand

Constants, all chosen, none hardware:

| Limit | Value | Where |
|---|---|---|
| Devices | 16 | `crates/helmsman-nodecore/src/iomap.rs:140` `MAX_DEVICES` |
| Points, one device | 32 | `iomap.rs:142` `MAX_POINTS_PER_DEVICE` |
| Points, whole map | 96 | `iomap.rs:144` `MAX_POINTS` |
| Bool numbers, one device | 0 to 31 | `iomap.rs` `BOOL_WINDOW_BITS` |
| Numeric image, each direction | 128 bytes | `iomap.rs:154` `NUM_BYTES` |
| EtherNet/IP assembly | 128 bytes | `iomap.rs:158` `MAX_ASSEMBLY` |
| Shortest RPI | 10 ms | `iomap.rs:160` `MIN_RPI_MS` |
| Map text | 4096 bytes | `iomap.rs:138` `MAX_TEXT` |
| Program + map, together | 8140 bytes | `crates/helmsman-nodecore/src/program.rs:41` `MAX_SOURCE` (an 8 KiB slot) |
| Shared values | 32 | `iomap.rs:168` `MAX_SHARES` |
| Internal heap | 288 KiB, PSRAM as a second region | `crates/helmsman-node-p4/src/bin/node.rs:55` `HEAP_SIZE` |
| Settings + both program slots | 24 KiB `nvs` partition | `crates/helmsman-node-p4/partitions.csv:15` |

The target machine against them:

| Limit | Target machine | |
|---|---|---|
| 16 devices | 16 drives + at least one I/O block + a valve terminal = 18 or more | over |
| 96 points | 16 × ~7 + 32 + 25 ≈ 170; at a bare 3 an axis still 105 | over |
| 128 B numbers out | target and velocity as 32-bit values: 8 B × 16 = 128 B, full with nothing else | at the edge |
| 32 bools a device | 32 sensors on one block: exactly full; 25 valves fit | fits |
| 4 KiB map | ~190 lines at ~35 B ≈ 6.5 KB | over |
| 8140 B program + map | the map alone fills it | over |

Measured on the P4 (docs/EDGE.md, Phase 3 "On the board"): the 431-line
batch-mixer cell (12 KB of source) compiled on the node in under 80 ms,
ran in 0.95 to 1.05 ms of a 10 ms scan, held 253 KB of heap and peaked at
377 KB compiling (spilling into PSRAM). It **ran but could not be kept**:
it is bigger than its flash slot. Host figures for the compiled form
(docs/EDGE.md, "Numbers measured on the Studio"): about 200 KB fixed plus
about 0.8 KB a source statement, 1.5× that while compiling; `Value` is 32
bytes (an `i128` and a tag).

Not limits: the wire (16 Class 1 connections at 10 ms with full 128-byte
assemblies both ways is about 5 Mb/s of 100), and scan lateness (94 to
141 us at most, measured with two and three devices).

## The order the limits bite in (one session's reading, not decided)

1. **The map caps and the flash slot.** They refuse the target machine
   before anything runs. The slot already refuses a real 431-line program.
2. **RAM for the compiled program.** Once the caps are raised, a program
   for 16 axes is plausibly 2 to 4 times the cell, so it lives mostly in
   PSRAM.
3. **Scan time.** The cell used a tenth of the scan; what PSRAM does to
   that is unmeasured.
4. **The kind of motion, which no constant moves.** Cyclic EtherNet/IP at
   10 ms or more is indexing: the node sends "go to X at V" and each drive
   runs its own profile. Coordinated motion (gearing, camming, interpolated
   paths across axes) needs CIP Motion or EtherCAT-class time sync, which
   neither the node nor the box does. If the 16 axes must move together,
   that decides the architecture, not the counts.

The same session's suggestion, offered to be argued with: treat a Skipper
as one station of a machine (about 4 to 6 indexing axes, a valve terminal,
an I/O block, a few hundred lines of program); raise the slot first (the
partition table), then the point and numeric caps; leave 16 devices; split
large machines by station and hand off through `share`.

## Guarantees a solution must keep

- **Safety does not ride the network.** E-stop and safe torque off are
  hardwired; a device's own comms-loss state is the machine's protection
  when a node goes silent (docs/EDGE.md, "The short answer").
- **The scan stays bounded**: the instruction budget and a wall-time
  watchdog; a late scan skips, it never bursts. (Not what the firmware
  does today: scans bunch after every stall, "Results" below. It stays the
  guarantee; the fix is the first card of "What to fix".)
- **Old maps and programs still load.** A one-device bool map keeps its
  addresses (`iomap/tests.rs` pins them); a firmware rolled back past a
  change must not misread what a newer one stored (the 2048 to 4096
  `MAX_TEXT` change already costs that, docs/EDGE.md).
- **One map text means the same on a box and on a node**, in the box's
  driver names.
- **A device that is down costs the others nothing** (one task and socket
  a device; one failed dial every 2 s in the whole node, `dial.rs`).
- The node firmware is `no_std` Rust on esp-hal; nothing in this repo may
  take a dependency without the review in ~/.claude/rules/dependency-review.md.

## Levers already known (costs as far as anyone knows them)

- **A larger program slot**: a new partition table moves the settings, so
  every node is commissioned again (TODO.md `node-p4-followups`, notes).
- **Raising the point and numeric caps**: the image is bytes, so the RAM is
  small; the signal list is copied on each API request (about 60 B a
  point); bool and numeric address rules must keep existing addresses.
- **More devices**: about 1.46 KB of stack resources a socket and a
  1 080-byte task each (docs/EDGE.md, "RAM"), plus the neighbour-lookup
  rule with many absent devices.
- **A smaller compiled form**: boxed tree nodes, `String` names and 32-byte
  values; "room to shrink this by several times, but that is a
  representation change in the compiler" (docs/EDGE.md). It would help the
  box too. Compiling on the programming side and shipping a compact image
  is the other road; neither exists.
- **More than one node**: `share` (Modbus TCP tables, 32 values a node) is
  host-tested only, not run on a board. A cross-node signal needs an age, a
  timeout and a safe value when stale.
- **A box instead of a node** for a big machine: the box's own limits on
  devices and points were not checked for this statement.

## What nobody has measured

- 16 devices on the board at once, half of them absent (`node-multi-device`
  bench runs 4 and 5).
- Heap and scan time with the 12 KB cell and 16 devices together, and what
  running a program from PSRAM costs a scan.
- `share` between two boards.
- A real MDrive and E1213 on EtherNet/IP from one node together.
- The per-axis point count above is the MDrive profile's; another drive
  will differ.

## Brief for the Saturday run

You are the strategist for this one question, in a local session on the
Studio with the bench, while Nick sleeps. Answer the three questions at the
top with a ranked plan and the measurements that settle it.

1. **Setup.** A worktree from `origin/dev` under `.claude/worktrees/`, on
   a branch `strategy/node-capacity-<date>`. Read the main checkout's
   `.claude/handoff.md` first: it holds the bench as it stands (the
   Skipper's address and token, the image and map on it, the serial port,
   what the box is doing) and whether another session holds the bench. If
   one is mid-run on it, do the host work only and say so.
2. **Read**, in this order: this file; `CLAUDE.md`; `docs/EDGE.md`; the
   TODO.md cards `node-capacity`, `node-multi-device` and
   `node-p4-followups`; then the code the limits live in
   (`crates/helmsman-nodecore` iomap.rs, program.rs, dial.rs;
   `crates/helmsman-node-p4` bin/node.rs, io.rs, partitions.csv; the
   compiled form in `crates/helmsman-iec`). Check every limit and figure
   above against the code before you build on it, and correct what is
   wrong, saying what changed. Argue with the earlier reading where the
   evidence is against it.
3. **Measure on the board** what "What nobody has measured" lists and the
   plan depends on: 16 devices with half absent (simulated Modbus servers on
   Studio address aliases, never a stranger's address), heap, peak, PSRAM
   and scan time with the 12 KB cell and 16 devices, and what running from
   PSRAM costs a scan. Flash with `scripts/node-flash.sh` as the cards'
   notes say; a cargo-built binary cannot reach the LAN from a session, so
   talk to the board and the devices with `curl` or `/usr/bin/python3`.
   Before you change what is on the Skipper, record its image, map and
   program from its API, and put them back before you stop; say what it
   holds at the end. Host measurements are welcome too (`cargo run
   --release -p helmsman-iec --example trace_bench`, a realistic 16-axis
   program compiled on the host). Label every number measured (with the
   command) or estimated (with the reasoning).
4. **No motion and no new outputs.** Read the MDrive; never enable it or
   start a move (that waits for Nick). Drive no physical output beyond what
   the program already on the Skipper drives.
5. **Write it down.** Append `## The plan (strategist, <date>)` below this
   brief: each change, what it buys in axes, points or program lines, its
   cost (RAM, flash, compatibility, safety), how the bench proves it, the
   order; the rule for splitting a big machine across Skippers or onto a
   box, and what that split still lacks. Under `node-capacity` in TODO.md,
   one card per build step in the board's format (`result:`, `needs:`,
   `depends:`, `est:`, `difficulty:`, `id:`, `asked:`, `by: strategist
   node-capacity`). What only Nick can decide (money, hardware, a changed
   public interface or a removal, breaking stored maps or programs) goes
   under "Open questions for Nick" as a question card with the options and
   your pick. Do not tick `node-capacity` and never write an `answer:`.
6. **Limits.** Change only `PERFORMANCE.md` and `TODO.md`; measurement
   scratch stays under `scratch/`, uncommitted. No code, test, CI or
   dependency change. Run `./scripts/lint.sh` and `cargo test --workspace
   --locked` before the push and read their exit status (a timing test that
   fails under load and passes alone is load: say so). One DRAFT pull
   request into `dev`, `docs: Skipper capacity plan (strategist)`. Never
   push to `dev`, `staging` or `master`.
7. **End.** One push notification when done or blocked. In the PR and the
   session: the ranked steps a line each, one Skipper's ceiling today and
   after the plan (axes, points, program lines), measured versus
   estimated, the questions for Nick, and what the Skipper holds now.

## The test procedure (2026-11-28)

Nick, 2026-11-28, starting the run: use the connected devices, bring the
Murrelektronik block into a test procedure that validates performance, and
switch digital I/O to simulate a machine and find the worst-case latency.
That changed three things in the brief above: the run switches outputs (the
E1213's DO-00 and the IMPACT67's channels, which have nothing wired; the
MDrive is still read and never enabled), it leaves a harness in the repo
and not only a plan, and it may put a test build on the Skipper.

`make node-bench` (scripts/node-capacity-ladder.sh, which drives
scripts/node-capacity-bench.py) is the procedure. It needs the Skipper's
token in `NODE_TOKEN` and runs with Apple's python, so it works from an SSH
or agent session. It saves what the Skipper holds, loads it rung by rung,
watches each rung for `SECONDS_PER_RUNG`, writes
`target/bench/<run>/<rung>/report.json`, and puts the Skipper's own map and
program back.

**What is measured.**

- **Loop time**: scans from the scan that writes an output to the scan that
  reads the input it causes. A probe program (generated, `main.st` in the
  rung's folder) toggles one output per device, counts scans until the
  paired input follows, waits 1 to 7 scans so it does not lock to a device's
  cycle, and repeats. It keeps a histogram (1, 2, 3, 4, 5, 6 to 10, 11 to
  20, more scans), the worst loop per device, and the loops given up after
  3 s. This is the latency a program sees: it includes both scans, the
  node's I/O task, the wire and the device, and it is quantised to the
  10 ms scan. The first 30 s after a deploy are not counted.
- **Scan time and lateness**: `/api/modules` once a second (its window is
  the newest 128 scans, so the largest window maximum is the run's), and
  the count of late scans.
- **Each device's poll round**, from the device's side: the simulated
  devices time the gap between two reads, and count the replies this
  machine had to send again (a reply the Skipper did not acknowledge).
- **Heap**: internal used and peak, PSRAM used, from `/api/node`.
- With a **bench build** on the Skipper (`NODE_BENCH=1
  NODE_BENCH_SINK=a.b.c.d:9514 scripts/node-build.sh image node`, then
  `SINK=1` for the ladder): where a scan's time goes (inputs, program,
  outputs, signal list, publish) as mean and maximum over the whole run,
  the longest and shortest time between two scans, and how many scans
  started more than two scans or less than half a scan after the one
  before. The line goes out every second over UDP.

**The loops, device by device.**

| Device | Output | Input | What the loop goes through |
|---|---|---|---|
| Simulated Modbus TCP device (the harness) | `coil:0` | `di:0` | The Skipper's Modbus round and the wire; the device answers at once |
| Moxa E1213, EtherNet/IP, RPI 100 ms | `do:0` | bit 0 of `in:50:u8` | The unit's own report of DO-00 in its input assembly: its firmware and both RPIs, not its terminals |
| Murrelektronik IMPACT67 55089, RPI 10 ms | `out:0.0` (port 0 pin 4) | `in:0.1` (port 1 pin 4) | Its terminals: needs an M12 jumper from port 0 pin 4 to port 1 pin 4 (`MURR_JUMPER=1`); the block's inputs do not follow its outputs without one (docs/devices/murrelektronik-impact67-e.md) |
| Novanta MDrive | none | read only | Nothing: it is in the map as load, with no `out` line, so its output assembly stays zero |

**The rungs.** `real` (the real devices alone), `sim4`, `sim8`, `sim16`
(simulated devices added until the map has 16), `refuse` (half the
simulated devices stop listening after the map is saved), `silent` (half
stop answering), `hammer` (two connections asking the API as fast as it
answers). Every device gets a valve and its feedback and then a register and
its echo until the point cap or the program slot is full, whichever comes
first.

**Where the simulated devices live.** `WHERE=ports:192.168.33.10` (the
default) puts every one on a port of one address of this machine, which
needs nothing set up. `WHERE=aliases` gives each its own address,
192.168.34.1 and up, which needs those addresses on en0 first (sudo, so a
hand-off) and is the case that fills the Skipper's table of neighbours
(eight entries, smoltcp's default).

## Results (bench, 2026-11-28 night and 2026-11-29 morning)

Measured with `scratch/overnight.sh` in the run's worktree: the ladder at
1800 s a rung on a bench build of dev 7ec9b14b (`bench3`), then the two
heaviest rungs on the same build with 24 receive frames in place of 10
(`bench3-rx24`, an experiment, not in this change). Real devices: the
E1213 (RPI 100 ms, DO-00 switching, nothing wired) and the MDrive (read
only, never enabled). Simulated devices: Modbus TCP servers on ports of
192.168.33.10. Every number below is measured; the raw files are
`target/bench/night-a` and `night-b` (`report.json`, `samples.jsonl`,
`sim.jsonl`, `node-report.log`), which stay on the Studio.

**Not run:** the IMPACT67 (it sent nothing in a 25 s capture on
2026-11-29 00:26 CT, no DHCP request and no answer to ListIdentity, so it
was unpowered or unlinked); the terminal loopback (no M12 jumper). The
night's `hammer` rung on 10 receive frames did not start (the harness's
simulator found its ports still held by the rung before; the ladder now
waits for it to exit) and was run again in the morning
(`scratch/morning.sh`: `target/bench/morning-a`, `morning-alias`,
`morning-big1`, and `alias2` from `scratch/alias2.sh`).

| Rung | Devices / points | Scan mean / max (ms) | Late scans of 179 894 | Longest gap between scans (ms) | Loops in 1 scan | Loops over 20 scans | Worst loop (ms) |
|---|---|---|---|---|---|---|---|
| `real` | 2 / 4 | 0.14 / 1.08 | 0 | 17.5 | (E1213 only: all 11 to 20) | 0 | 190 |
| `sim4` | 6 / 28 | 0.55 / 1.83 | 18 | 19.2 | 87.8 % | 0.001 % | 280 |
| `sim8` | 10 / 52 | 1.10 / 2.66 | 543 | 22.5 | 84.4 % | 0.10 % | 420 |
| `sim16` | 16 / 68 | 1.79 / 3.51 | 1 965 | 24.7 | 54.6 % | 1.58 % | 730 |
| `refuse` (7 of 14 simulated stop listening) | 16 / 68 | 1.76 / 3.65 | 2 178 | 25.5 | 75.7 % | 0.07 % | 2 790 |
| `silent` (7 of 14 accept and never answer) | 16 / 68 | 1.63 / 3.46 | 2 108 | 24.3 | 68.6 % | 0.19 % | 390 |
| `sim16`, 24 receive frames | 16 / 68 | 1.94 / 3.99 | 2 263 | 25.4 | 61.4 % | 0.005 % | 280 |
| `hammer`, 24 receive frames | 16 / 68 | 2.39 / 4.53 | 31 390 | 42.6 | 4.1 % | 2.79 % | 650 |
| `hammer`, 10 receive frames | 16 / 68 | 2.35 / 4.37 | 21 366 | 44.8 | 9.5 % | 18.1 % | 1 450 |
| `sim4`, an address a device (6 addresses, 600 s) | 6 / 28 | 0.57 / 1.83 | 6 of 59 898 | 19.5 | 87.9 % | 0 | 200 |
| `sim8`, an address a device (10 addresses, 600 s) | 10 / 52 | 1.19 / 2.76 | 28 267 of 59 803 | 106 996 | 88.3 % | 0.44 % | 2 990 (893 lost) |
| `sim16`, an address a device (16 addresses) | 16 / 70 | 1.80 / 3.63 | 92 519 | 74 029 | 77.8 % | 0.56 % | 2 990 (5 729 lost) |
| Experiment image `big1`: 20 devices, 24 receive frames | 20 / 173 | 5.68 / 8.14 | 11 551 | 52.8 | 0 % | 34.0 % | 1 010 |

What the rows say:

- **The scan itself is not the limit.** Sixteen devices and 68 points with
  a program that touches every point cost 1.8 ms of the 10 ms scan, 3.5 ms
  at worst. The time grows with the points: the program step is 0.12 ms
  with 4 points and 1.0 ms with 68, inputs 0.30 ms, outputs 0.49 ms, the
  signal list 0.20 ms (2.5 ms at worst). The same probe program scans in
  4.3 us on the Studio, about 195 times faster.
- **Scans arrive late as devices are added, though each is short.** None
  late with 2 devices, 1 in 92 with 16. The longest wait between two scans
  was 17 to 25 ms in every rung, so something other than the scan holds
  the processor for up to a scan and a half.
- **Scans bunch after a stall.** About 1 800 scans a rung started less
  than 5 ms after the one before, in the 2-device rung as well (2 829 with
  16 devices, 49 266 with the API hammered). The scan loop is an embassy
  `Ticker` (bin/node.rs:521), which catches up on ticks it missed. "A late
  scan skips, it never bursts" under "Guarantees" above is not what the
  firmware does.
- **Ten receive frames are too few for sixteen devices.** With 10
  (ethernet.rs:34) the simulated devices re-sent 1.23 % of their replies
  and the Skipper reconnected 3 115 times in 30 minutes (a reply lost, the
  200 ms Modbus timeout, a new connection). With 24: 0.03 % re-sent, no
  reconnect, the worst loop 280 ms instead of 730 ms, loops over 20 scans
  down from 1.58 % to 0.005 %. It did nothing for late scans (2 263). A
  20 s capture during the 10-frame rung is
  `scratch/skipper-20261129T062834Z.pcap`.
- **A reader of the API is the heaviest load measured.** Two connections
  asking as fast as they were answered got 50 requests a second; 17 % of
  scans were late, the worst by 47 ms; loops done in one scan fell from
  61 % to 4 %; a device's poll round went from 6.7 ms to 35.8 ms; five
  simulated devices dropped for a second or more; internal heap peaked at
  246 KB of 288 KB with 242 KB of PSRAM in use.
- **Absent devices: the healthy ones kept working, with two exceptions to
  "a device that is down costs the others nothing".** No healthy device
  lost a loop in either rung (the 3 528 lost loops are the seven absent
  devices', 504 each). One healthy device (`s01`) saw one 2.79 s loop when
  seven refused connections. And a device that accepts a connection and
  never answers is dialled again after every 200 ms timeout: 60 871
  connections in 30 minutes, about 34 a second, against the "one failed
  dial every 2 s in the whole node" that holds for a refused one.
- **The E1213's loop is its RPI.** At 100 ms each way every loop took 11
  to 20 scans, 190 ms at worst alone and 570 ms with 16 devices and 10
  receive frames.
- **The program slot refuses the target before the point cap does.** 16
  devices, 68 points and the probe are 8 053 B of the 8 140 B slot; 96
  points with a program that uses them do not fit.
- **Heap.** Internal use peaked at 198 to 229 KB of 288 KB in the ladder
  rungs; PSRAM in use grew from 44 KB (2 devices) to 149 KB (16).
- **Sixteen devices at sixteen addresses do not run.** The same rung
  with an address a device (192.168.34.1 to .14) in place of ports of one
  address: half the scans late, one wait of 74 s between two scans, every
  device (the two real ones too) reported down in about half the samples,
  5 729 loops given up, 260 of 1 800 API samples unanswered (one answer
  took 13 s). After each stall the scans it missed ran back to back
  (93 806 started under 5 ms after the one before). The Skipper keeps
  eight neighbours (smoltcp 0.13.1's default, build.rs
  `IFACE_NEIGHBOR_CACHE_COUNT`; nothing in the firmware's build raises
  it), and sixteen devices and this machine are seventeen. That the table
  is the cause is a reading of the count, not something this run proved.
  The two shorter rungs agree with it: six devices at six addresses
  (seven neighbours with this machine) ran as they do on one address, no
  loop lost and 6 late scans in 10 minutes; ten devices at ten addresses
  (eleven) had 47 % of scans late, one wait of 107 s between two scans and
  893 loops lost.
- **Two runs of one rung differ.** `hammer` gave 17 % and 12 % late scans
  on two builds that differ only in receive frames, which the 16-device
  rungs say does not move late scans. Late scans and worst loops need a
  wide pass line; the scan's mean time repeats within a few percent.
- **The target machine, forced onto the board.** `big1` is not a release
  build: device cap 20, point cap 192, 256 numeric bytes, 24 receive
  frames, heap 252 KiB, and the 16-axis machine's map (5.5 KB) and program
  (11.3 KB) compiled in because the slot cannot hold them. It ran for
  30 minutes with no loop lost: scan 5.7 ms mean and 8.1 ms at worst of the
  10 ms; 6.4 % of scans late; no loop closed in one scan and a third took
  more than 20; a device's poll round 114 ms on average; internal heap
  250 KB and PSRAM 251 KB in use. It is past what one Skipper should be
  asked to do at a 10 ms scan.

## What to expect from one Skipper (the baseline)

On dev 7ec9b14b, a 10 ms scan, the stock caps (16 devices, 96 points, an
8 140 B slot for map and program together), with nothing reading the API
harder than a page does. "Loop" is output written to input read back, as
the program sees it.

| Machine | Scan | Late scans | Loop through a Modbus TCP device | Verdict |
|---|---|---|---|---|
| Up to 6 devices at 6 addresses, 28 points | 0.55 ms mean, 1.8 ms worst | 1 in 10 000, by up to 13 ms | next scan 88 % of the time; worst 110 ms | The most to promise today |
| 10 devices behind 3 addresses, 52 points | 1.1 ms mean, 2.7 ms worst | 3 in 1 000, by up to 19 ms | next scan 84 %; 0.1 % over 200 ms; worst 420 ms | Holds only where devices share addresses (a gateway) |
| 16 devices behind 3 addresses, 68 points | 1.8 ms mean, 3.5 ms worst | 1 in 92, by up to 25 ms | next scan 55 %; 1.6 % over 200 ms; worst 730 ms; each device reconnects about every 8 s | Runs, degraded |
| 10 or 16 devices, an address each | | half | devices down a third to half of the time, scans stop for up to 107 s | Does not run |

**The highest expectation, as a sentence:** today one Skipper runs a
station of six Ethernet devices and about thirty points on a 10 ms scan,
sees an input one scan after it changes seven times in eight, and does
not wait more than about a tenth of a second for a healthy Modbus device;
an EtherNet/IP device answers in about two of its own cycles (the E1213
at 100 ms: 110 to 200 ms). Seven device addresses is the most the count
of neighbours allows with a programmer connected and was not run; ten
fail. The ten-device and sixteen-device numbers are what the Skipper does
once the address limit is fixed, measured with the devices behind one
address.

**What not to promise:** a scan every 10 ms exactly (the wait between two
scans reached 17 ms with two devices and 25 ms with sixteen); a loop
faster than a device's own cycle; the numbers above while something polls
the API at tens of requests a second; more points than a program that
uses them fits in the slot (68 with the probe).

## What moves the numbers

| Variable | Measured over | Effect | Kind |
|---|---|---|---|
| Points a program touches | 4 to 68 (173 on `big1`) | scan time: about 26 us a point (0.14 ms at 4, 1.79 ms at 68, 5.7 ms at 173) | linear, repeats within a few percent |
| Devices | 2, 6, 10, 16 | late scans: 0, 18, 543, 1 965 in 30 minutes; loops over 200 ms: 0, 0.001 %, 0.10 %, 1.6 % | worse than linear |
| Device addresses | 3, 6, 10, 16 | 3 and 6: no effect. 10: 47 % of scans late, a 107 s stop, 893 loops lost in 10 minutes. 16: 51 % late, a 74 s stop, 5 729 lost in 30 | a cliff |
| Receive frames | 10, 24 at 16 devices | replies sent again 1.23 % to 0.03 %; reconnects 3 115 to 0; worst loop 730 to 280 ms; late scans unmoved | a threshold |
| API requests | a page's 1 a second, 50 a second | late scans 1.3 % to 17 %; loops in one scan 61 % to 4 %; poll round 6.7 to 36 ms | the largest single effect |
| A device's own cycle | E1213 at RPI 100 ms | every loop 11 to 20 scans, whatever else runs | fixed by the device |
| Devices that are away | 7 of 16 refusing, 7 of 16 silent | no healthy loop lost; a silent device is dialled 5 times a second | small |
| Program and map size | 2.2 to 8.1 KB | the slot refuses at 8 140 B: 68 points with the probe | a wall |

Not varied yet: the scan period (10 ms throughout), EtherNet/IP RPIs
other than 100 ms, the real IMPACT67, the terminal loopback, more than
two API connections.

## The suite that holds the baseline

Two layers, because a board cannot run in CI.

- **On the bench: `make node-bench-check`.** The ladder at 1800 s a rung
  with `BASELINE=scripts/node-capacity-baseline.json`; each rung's
  `report.json` is held to that file's pass lines
  (`scripts/node-capacity-bench.py check`) and the run exits 1 when one is
  crossed. A rung the file does not name fails, so a new rung cannot pass
  by having no line. It runs before a Skipper firmware release and after
  any change to the node's scan loop, I/O tasks, network setup or caps.
- **In CI: host tests** (crates/helmsman-canvas/tests/node_capacity_bench.rs
  and beside it) for what a board is not needed for and a clock is not
  used for: the bytes of slot a generated rung takes, the harness's own
  arithmetic, the check's verdicts on kept reports.

**The pass lines** are the measured baseline with a margin, not round
targets: the scan's mean within 25 %; late scans, loops over 20 scans and
the worst loop within twice the baseline (they differ run to run); no
loop lost on a device that is up; no sample unanswered beyond the
baseline's. The file states each margin and the few places it leaves this
rule (late scans as a share of scans, heap within 10 %, a floor where the
baseline measured nothing, the lost loops of `refuse` and `silent` held
from both sides). Its count lines are for an 1800 s rung. The seven
reports the lines were drawn from are kept in
crates/helmsman-canvas/tests/fixtures/node-capacity/, and CI shows each is
within its own lines and that a copy made worse in one number is not. A fix that improves a number lowers its line in the same
change, with the run that shows it. The lines are Nick's to move.

## What to fix, in order (cards under `node-capacity` in TODO.md)

1. `node-scan-no-burst`: a late scan skips. It is a guarantee the firmware
   does not keep, and every other fix is measured through it.
2. `node-neighbour-table`: more than six or seven device addresses. Until
   it lands that is the supported machine, whatever the device cap says.
3. `node-api-off-the-scan`: a programmer's page, a trend or a script must
   not cost the machine its scan.
4. `node-rx-frames`: 24 receive frames, which makes 16 devices behave as 10
   do today.
5. `node-silent-redial` and `node-scan-per-point`: smaller, independent.

Raising the caps (points, numeric bytes, the program slot through a new
partition table: TODO.md `node-p4-followups`) comes after these. The
experiment image shows the target machine's 20 devices and 173 points fit
in RAM and scan in 5.7 ms, and that at that size no loop closes in one
scan: more capacity without items 1 to 4 buys a slower machine.
