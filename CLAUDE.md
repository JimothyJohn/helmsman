# Helmsman (this repo)

Rust cargo workspace (crates/helmsman-*). The map of the code is
docs/ARCHITECTURE.md; the plan and the open questions are TODO.md (the /todo
board). Branch flow and everything general is in ~/.claude/CLAUDE.md.

Tier: prod

That line puts this repo on the hardened path in `~/.claude/CLAUDE.md` ("Two speeds"): PR into `dev` on a green `gate`, `/verify` and its stamp before every push, the reviewer on each change. It is Nick's to add or remove.

## Gate (before every push, each command on its own, unpiped)

- `./scripts/lint.sh`: fmt, clippy pedantic with warnings denied, helmsman-plc
  without default features, and helmsman-canvas for wasm32. CI runs only fmt
  and clippy of these, so the last two are yours to keep green. On a Mac
  it also lints helmsman-l2 for aarch64-linux: CI is Linux, so code behind
  `cfg(target_os = "linux")` is never compiled here and three casts in it
  failed CI after a green local gate (2026-11-11). New `cfg(target_os)`
  code gets its other half linted the same way in `lint.sh`.
  It lints the two node firmwares too (crates/helmsman-node-p4, and
  crates/helmsman-node where the esp toolchain is installed): they are
  not workspace members and no CI job builds them, and the ESP32 one
  stopped compiling unnoticed when helmsman-nodecore changed (2026-11-24).
- `cargo test --workspace --locked`. A new API route, canvas tab or relay
  profile fails it until docs/FEATURES.md has it under a feature with a
  journey (docs/PARITY.md, "Adding a feature").
- After a change the native suite cannot see (anything behind
  `cfg(target_arch = "wasm32")`, panel layout): `make canvas-web` then
  `make canvas-smoke` (`BOX=1` for the box-served page too) drives the
  browser build headless and leaves a screenshot per step in
  target/canvas-smoke/ to look at (2026-11-08).
- One full gate or browser run on the machine at a time. Three at once
  on 2026-12-02 starved each other into timeouts that were no finding.
  A shell that waits for one is bounded and watches a pid or a marker
  file: `pgrep -f` on a pattern its own command line contains matches
  itself, and sixteen such waiters kept each other alive for a day.

## Rules that cost a day to learn

- **`box` is a feature boundary.** helmsman-plc's store, API, policy, bundles,
  site discovery and OPC UA sit behind its default `box` feature (WASM behind
  `wasm` and sink TLS behind `https`, both on with the defaults), and
  helmsman-plc must still build without them (`lint.sh` checks it). New
  code that touches the network, SQLite, TLS or the OS goes behind `box`
  (and its test targets get `required-features = ["box"]`). The canvas
  ships as wasm32 on helmsman-iec and helmsman-diagram alone; helmsman-plc
  is only its native dev-dependency (the real box API in its tests).
  crates/helmsman-canvas/tests/wasm_deps.rs fails if a native-only crate
  reaches the canvas.
- **`unsafe` lives in helmsman-l2 and nowhere else.** Every other crate
  forbids it; a system call the safe crates in the tree cannot make
  (raw Ethernet today) goes there, one libc call per block with its
  safety comment. It reaches a binary only through helmsman-plc's
  `profinet-io` feature, which stays out of `default` until a real
  PROFINET device has passed the bench (TODO.md `mdrive-bringup`), as
  `enip-io` did (2026-11-11). One named exception (Nick, 2026-12-13):
  each node firmware's panic hook carries `#[unsafe(no_mangle)]` on
  `custom_halt` (crates/helmsman-node-p4 and crates/helmsman-node
  `src/lib.rs`), a linker name the panic library requires. That one
  attribute and nothing else; no `unsafe` block or other attribute.
- **Test helpers that start the binary** (`plc()` in tests/bin.rs and its
  copies) pass `--opcua off`; a subcommand (`account`, `bundle`) must be the
  first argument, so those helpers build a bare `Command`. A box a test
  spawns (one that keeps running) gets `HELMSMAN_EXIT_WITH_STDIN=1` and a
  piped stdin its `Child` keeps, so it dies with a killed test; don't set
  it on `.output()` runs (that closes stdin at once).
- **Timing in tests.** No fixed sleeps before an assertion: wait with a
  deadline (`wait(...)` in tests/reload.rs). Watchers start once the state
  they watch holds. The suite must pass with 6 copies running at once.
  A box's reads (`/api/modules`, `/api/signals`, the values stream) are
  the live view the scan thread publishes every few ms, so they lag a
  control or a deploy by a tick: wait for the new state, never read it
  right after the reply (a stop test did and failed CI on 2026-11-07).
- **The line is `dev` → `staging` → `master`** (Nick, 2026-11-25).
  `staging` is protected like `dev` (`gate`, `interop`) and only ever
  takes a promotion PR from `dev`, merged on green; `staging` → `master`
  is Nick's, by `make ship`. `make staging` (scripts/ship.sh --staging)
  checks the four repositories' dev tips and promotes them to their
  `staging` branches; `make ship` checks the staging tips and promotes
  those to production (docs/PARITY.md). ci.yml's push run covers `master`
  and `dev` only, so a promotion is gated by its PR's checks.
- **dev no longer requires branches to be up to date** (turned off
  2026-11-06): a green PR lands without re-running behind each merge; the
  push run on dev catches a clash. Nothing updates an open PR when dev
  moves any more (update-branches.yml, removed 2026-12-03: each merge
  restarted every other open PR's 20-minute gate), so a PR's checks ran
  against the dev it was cut from.
- **Protocol claims** get a docs/SOURCES.md entry and a § / page citation.
  Language claims too, but IEC 61131-3 itself is not held (Nick,
  2026-11-08): cite the secondary references in its SOURCES.md entry,
  marked secondary, or the oracle test that pins the behaviour, never a §
  of the standard.
- **A device reply that will not decode: capture it before theorising.** A
  20 s `tcpdump` (sudo, so a hand-off script) settled the E1213's echoed
  socket-address item and showed the refusal the strict decode hid
  (2026-11-07, docs/devices/moxa-iologik-e1213.md). Hold the captured bytes
  as a regression test, and make the device's own answer readable.
- **A device that will not come back: look at the box before the
  network.** `sample <pid>` (no sudo) shows what each link thread is
  doing, and `scripts/enip-probe.py` asks the E1213 for its identity
  from the same launch context. On 2026-11-07 the link thread looped on
  a ListIdentity sweep whose send failed, and the probe run with
  Homebrew's python said `No route to host`: macOS Local Network
  privacy, not the firewall or the driver. Any box that talks to bench
  devices runs as a LaunchAgent (the try box's entry below).
- **A panel is only ever laid out at the width something forces.** The
  right panel sat 48 pt wider than its 236 pt default for as long as it
  had three tabs, so the model combo and the field hints that overflowed
  236 pt were never seen until the third tab went (2026-11-08). New panel
  content gets a test at the panel's default width, not only
  `every_tab_leaves_the_panels_their_width`.
- **A resizable egui panel grows to any row that overflows it, every
  frame.** A label in a plain `horizontal`, a combo box or field at full
  width beside a scroll bar, a grid cell with a full-width button: each
  widened the side panel by a third on 2026-11-01. Wrap rows
  (`horizontal_wrapped`), cap widths to the column, leave 12 pt for the
  bar, and keep `every_tab_leaves_the_panels_their_width` (ui_tests.rs)
  green: it visits every tab and asserts the panels stayed put.
- **egui does three things nobody asked for** (2026-12-02, the question
  card and the Space snap). Space or Enter on a focused button is a
  click, so a rule about keys that only reads key events is bypassed
  by Tab then Enter: test the keyboard path to every button the rule
  covers. A temp value under one id is shared by everything drawn in
  the frame, so two panes that collect into it read each other's rows:
  clear it before each pane's body and read it right after. A truncated
  label reports the width it was cut to, so the width a name needs is
  measured where the label is laid out, from the whole text.

## Voice (anything a user reads: the site, README intro, UI text, release notes)

The reader is a controls or plant engineer, not a developer. Lead with
benefits and leave the mechanics out: **simple** (no cloud to run the
machine, no licences, nothing to install), **secure** (a line and a link
to /security/, where the memory-safe language and few dependencies live),
**reliable** (a word or a short line, no internals). The headline is "Say
what it should do. See it work." (Nick, 2026-11-21): describe, visualize,
approve. **Never "agent" or "agentic" on the marketing pages** (home,
programming/, skipper/, security/, find/, library/, the datasheet): say
Helmsman, the machine, or what happens. /help/ follows the UI, whose panel
is labelled Describe, with no "Agent" in it (Nick, 2026-11-22). **No status, roadmap, forecasts or "early
release"** anywhere a visitor reads, and no dollar amount on the device
bounty ("get connected, get paid"). Don't feature the relay. The edge
node is the **Skipper**. The site is a hub (docs/index.html) with spokes,
sharing docs/site.css and site.js; no in-page anchor nav. Proven IEC
61131-3 Structured Text, no ladder and proud of it. EtherNet/IP (CIP) and
Modbus TCP, Ethernet only; a pure soft PLC with I/O in remote modules
(e.g. Moxa ioLogik). IO-Link is named only as "based on the IO-Link specification"
(Nick, 2026-11-15; docs/SOURCES.md has the notice): no compliance or
conformance claim and no logo. Never mention Rust, crates, the Raspberry Pi or the model vendor
by name. Claims must be true of what is built. Write like an engineer, with
no AI tells: no "you don't X, you Y", "X, not Y" contrasts used as flourish,
staccato fragments ("On purpose."), triplets or semicolon-chained slogans.

## Errors a user meets (Nick, 2026-12-01)

Every failure the box, the Skipper or the page reports says what happened
in plain words, so the engineer understands it: what was not done, and
whether anything was changed. A wait that runs out says it timed out; it
never looks like a result, and never like "nothing changed" unless that is
known. When the cause is in the software, a fault the Agent can reach, the
Agent tries to fix it. When it is not (wiring, power, an address, a device
that will not answer), the error says what to check, so the engineer can
help the Agent or fix it at the machine. Text follows the Voice section above.

## Checkouts and services (Nick, 2026-11-06)

- **The main checkout stays on `dev`.** No feature work in
  /Users/nick/github/helmsman itself: every branch gets a worktree.
- **Worktrees live under `.claude/worktrees/` only** (the Agent tool's and
  hand-made ones alike: `git worktree add .claude/worktrees/<topic> -b
  <branch> origin/dev`). No `../helmsman-*` siblings, except the service
  checkouts below.
- **One branch, one worktree.** Never `worktree add -f` or
  `--ignore-other-worktrees`: a branch checked out twice moves under the
  other copy, which then shows every file of the newer commit as a change
  (three such trees, 100+ "changed" files each, on 2026-11-06).
- **`scripts/prune-branches.sh` removes merged worktrees** (clean, HEAD in
  origin/dev or origin/master) before it deletes branches; a locked
  worktree is kept. Remove yours when its PR merges anyway.
- **Services run from a locked, dedicated checkout, never from an agent's
  worktree.** Today there is one:
  - Try box, `../helmsman-try` (locked). **Off unless a task needs it**
    (Nick, 2026-11-14: "I only want to try it when it's necessary, shut
    it down if it's not"): while up it holds the E1213's one
    EtherNet/IP connection and listens on :8081 on every interface.
    Start: `launchctl enable gui/501/io.advin.helmsman-try`, then
    `launchctl bootstrap gui/501
    ~/Library/LaunchAgents/io.advin.helmsman-try.plist`. Stop when done:
    `launchctl bootout gui/501/io.advin.helmsman-try`, then `launchctl
    disable gui/501/io.advin.helmsman-try` (or it starts at the next
    login). Don't rebuild or restart it to make a build "live".
    https :8081, state
    `scratch/try-state` and the relay token in that checkout's scratch/
    (sign-in in .claude/handoff.md). Rebuild at the dev tip and restart
    with one command: `~/github/helmsman-try/scratch/16-rebuild.sh`
    (untracked, in that checkout). From an `EnterWorktree` session that
    is a hand-off: its paths contain "github", which the isolation check
    reads as git. It runs as the LaunchAgent `io.advin.helmsman-try`
    (2026-11-07, `scratch/run-box.sh` in that checkout) in Nick's desktop
    session, because macOS Local Network privacy refuses LAN traffic to a
    binary started over SSH or from an agent session ("No route to
    host"; the box comes up but loses its devices). Restart:
    `launchctl kickstart -k gui/501/io.advin.helmsman-try` (works from
    SSH). A plain `kill` respawns it; stop for good with `launchctl
    bootout gui/501/io.advin.helmsman-try`. It lives in the desktop
    session: when the Studio is at its login window the box is gone and
    every `launchctl ... gui/501/...` answers "125: Domain does not
    support specified action" (2026-11-10: a logout at 17:06 ended it;
    `stat -f %Su /dev/console` says `root` then). Logging in at the
    Studio starts it again (RunAtLoad). Never start a box that needs
    the bench devices with `nohup` from a shell. The rebuild signs the
    binary (`~/github/helmsman/scratch/18-sign-try-box.sh`, identity
    "Helmsman Try" from `17-codesign-identity.sh`, identifier
    `io.advin.helmsman-plc`) because macOS keys the Local Network grant
    on the code requirement: an ad-hoc, linker-signed cargo binary gets a
    new identifier per build and the E1213 came back `No route to host`
    after every rebuild until the Allow was clicked again (2026-11-08).
  - Reclaim job, LaunchAgent `io.advin.helmsman-reclaim` (Nick,
    2026-11-25: "limit the dozens of GB of worktree build space"): daily
    at 04:30 `scripts/reclaim-targets.sh` deletes `target/` in worktrees
    that are merged or unbuilt for 12 h, never one locked or in use (a
    process's directory or binary in it). Log
    `~/Library/Logs/helmsman-reclaim.log`. `make reclaim` runs it now
    (`DRY_RUN=1` lists). Install `scripts/reclaim-targets.sh --install`,
    stop for good `--uninstall`. Every worktree keeps its own `target/`:
    a shared cargo `build-dir` was tried the same day and broke every
    test that starts a binary (cargo reuses one worktree's compiled test,
    with another worktree's paths in it), so do not share it.
  - Staging site, `https://staging.helmsman.advin.io` (Nick, 2026-12-02:
    "a public, internet (but restricted) facing instance, not a local
    server"): CloudFormation stack `helmsman-staging-site`
    (infra/staging-site.yaml, us-east-1) with the relay's
    `agent-relay-staging` beside it, one shared password. Nothing runs
    on the Studio. `make staging` updates it; by hand
    `scripts/staging-site.sh deploy|publish|check|password`
    (docs/PARITY.md, "The staging site"). Stop for good: `aws
    cloudformation delete-stack --stack-name helmsman-staging-site`
    after emptying its bucket, and the same for `agent-relay-staging`.
  - A new service (board, mock-up server) gets its own entry here first.
  - Anything else running is a leftover: `scripts/dev-processes.sh` lists
    every Helmsman process with its port and checkout, `--stop` stops all
    but a locked service checkout. Run it before you stop a session.
- **`wip/recovered-*` snapshots expire.** One older than 7 days gets a
  board card: keep (merge it somewhere) or drop.
- **The soft PLC runs on the Studio, not the Pi** (Nick, 2026-11-07).
  Every box you start, test against hardware or demo runs on this Mac
  Studio (the try box, when it is up). The bench Pi
  (`nick@192.168.3.20`, `codesys-pi`) is out of the loop, its
  `helmsman-plc` service stopped and disabled, so no two platforms claim
  the same devices. Don't deploy to it, start it or point a device at it
  unless Nick asks for the Pi by name in that session; the Pi cards on
  the board are parked until then. (SSH to it needs Nick's key in the
  agent: `ssh-add --apple-use-keychain ~/.ssh/id_ed25519`.)
- **One EtherNet/IP owner per E1213.** The unit (192.168.33.60) takes one
  exclusive-owner connection; a second box's `Forward_Open` is refused,
  0x0106 ownership conflict or 0x0100 connection in use. With the Pi
  out, the owner is a Studio box; a second Studio box reads the unit
  over Modbus TCP.
  Input Only is no way round it on this unit's firmware (V3.1): it holds
  one Class 1 connection of either kind, and an Input Only request
  beside it gets a bare 0x01 with no extended status (2026-11-10,
  docs/devices/moxa-iologik-e1213.md). Probe a unit with
  `/usr/bin/python3 -I`, a few requests at a time.

## Bench network (2026-11-20)

One unmanaged PoE switch carries the bench, supervictor's PoE rack and the
uplink to the house router since 2026-11-19, so 192.168.3.0/24 and the
house DHCP LAN (10.0.0.0/24) share one wire. The Studio is 192.168.3.10
static on en0 (Wi-Fi en1 is on 10.0.0.x, a DHCP lease: 10.0.0.41 became
10.0.0.10 on 2026-11-29 and the bench page's URL went with it, so read
`ipconfig getifaddr en1`, never a saved address). Ports are not recorded: an
unmanaged switch has no table to read.

| Device | Address | MAC |
|---|---|---|
| Bench Skipper (the first P4; its settings name is `press-5`) | 192.168.3.56 (:8080), the switch's last port since 2026-12-16 | e8:f6:0a:e8:16:e1 |
| Second P4 (also named `press-5`) | unplugged, not retired (Nick, 2026-12-16); was 192.168.33.56 | e8:f6:0a:eb:37:b0 |
| ESP32-S3 on USB | `/dev/cu.usbmodem83201`, serial B8:1F:3F:D0:DF:4C; not a Skipper, never flash it as one | |
| Moxa E1213 | 192.168.33.60 since 2026-11-24 (was 192.168.3.60; on the Skipper's subnet, Nick) | 00:90:e8:7e:af:be |
| Novanta MDrive | 192.168.33.1, its default (reach it with the en0 alias above) | 8c:1f:64:ad:89:20 |
| Bench Pi (parked) | 192.168.3.20, and 10.0.0.56 on the same port | 98:fe:54:51:5c:7d |
| Murrelektronik 55089, Balluff | not seen on 2026-11-20 (no frame in 25 s) | |

- **Don't run a box with `--dhcp en0` on the bench.** Its server would
  answer the house's clients beside the router's.
- **Find a device that will not answer** with a hand-off that aliases en0
  onto the factory subnets (192.168.100, .33, .127, .1, .0), sweeps them,
  sends a ListIdentity and captures 25 s; a unit that sends nothing in that
  time is unpowered or unlinked, not at an unknown address.

## Briefing workers (Nick, 2026-11-18)

A reboot on 2026-11-17 killed four workers at once; one had 40 minutes of
work and no commit, and two finished PRs would have merged unlooked-at.
Every worker brief in this repo says:

- **Open the PR as a draft** (`gh pr create --draft --base dev`).
  .github/workflows/automerge.yml turns auto-merge on for every non-draft
  PR into dev, so "no auto-merge" in a brief means nothing: the main
  session marks it ready once it has looked.
- **Commit at major milestones, and by about 40 minutes of work at the
  latest.** No stream of small `wip:` commits. Commit before the gate
  starts, not while it builds: the canvas and the box are stamped with
  the commit, and a commit made mid-build fails
  `the_canvas_and_the_box_of_one_checkout_carry_one_stamp`.
- **Long runs write into the worktree's `target/` or the checkout's
  `scratch/`**, never the session's /tmp scratch, which a reboot empties.
- **The brief itself is recoverable**: the card id, the branch and the
  worktree go into .claude/handoff.md when the worker starts, so a new
  session can hand the same work to a new worker.

## Next door

- `../agent-relay`: the relay (Rust, SAM, private repo JimothyJohn/agent-relay,
  deployed: serves helmsman/v7). The model it answers with is its deployment
  setting (`RELAY_MODEL`; OpenRouter upstream, DeepSeek V4.1 Flash by
  default), not a profile field. Client-agnostic; the box↔relay contract is its
  `docs/relay-protocol.md`. Helmsman's agent profiles are
  `agents/helmsman/<name>/` (ids `helmsman/v6`, ...); the bare `v6` and
  `explain-v2` the box asks for are aliases. A served profile never
  changes: a prompt or tool change is a new id.
- `.claude/handoff.md` (untracked): where the last session stopped.
