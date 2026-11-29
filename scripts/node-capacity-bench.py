#!/usr/bin/python3 -I
"""The Skipper capacity bench (PERFORMANCE.md, "The test procedure").

Loads a Skipper with a map of real and simulated devices and a probe
program, and measures what a machine builder asks: how long from the scan
that writes an output to the scan that sees the input it causes, how late
and how long the scans run, how often a device is polled, and how much
heap is left.

Stdlib only, and written for Apple's /usr/bin/python3: macOS Local Network
privacy refuses LAN traffic to other interpreters started from an agent
session or over SSH (CLAUDE.md).

    sim     simulated Modbus TCP devices, one a local address (192.168.34.1..)
    gen     write the map and the probe program of a rung to a folder
    snapshot  save what the Skipper holds (map, program, settings) to a folder
    load    check and save a rung's map, deploy its probe program
    watch   sample the Skipper once a second into samples.jsonl
    hammer  ask the API as fast as it answers, on N connections
    sink    keep a bench build's report lines (UDP, one a second)
    report  one rung's numbers from its samples
    restore put a snapshot's map and program back

The token is read from NODE_TOKEN and never printed.
"""

import argparse
import json
import os
import selectors
import socket
import struct
import sys
import threading
import time
import urllib.error
import urllib.request

SIM_NET = "192.168.34."
SIM_PORT = 1502
SCAN_MS = 10.0
# One simulated device: the points the probe program and the load use.
SIM_COILS = 2  # looped back to discrete inputs 0..1
SIM_HR = 1  # looped back to input register 0
MAX_DEVICES = 16
MAX_POINTS = 96



def endpoints(where, count, port=SIM_PORT):
    """The simulated devices' (address, port) list.

    `aliases`: one address a device, 192.168.34.1.. (scratch hand-off
    31-sim-aliases.sh adds them to en0): the case that fills the node's
    table of neighbours. `ports:ADDR`: every device on one address of this
    machine, a port each from 1502: needs nothing set up, and tells nothing
    about neighbours.
    """
    if where == "aliases":
        return [(SIM_NET + str(i), port) for i in range(1, count + 1)]
    if where.startswith("ports:"):
        return [(where[6:], port + i) for i in range(count)]
    raise SystemExit(f"--where: aliases or ports:ADDR, not {where}")


# ---------------------------------------------------------------- the node


class Node:
    def __init__(self, addr, port=8080, timeout=5.0):
        self.base = f"http://{addr}:{port}"
        self.token = os.environ.get("NODE_TOKEN", "")
        self.timeout = timeout

    def call(self, method, path, body=None, ctype="text/plain"):
        """(status, parsed JSON or text). Never raises on an HTTP status."""
        data = body.encode() if isinstance(body, str) else body
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if self.token:
            req.add_header("Authorization", "Bearer " + self.token)
        if data is not None:
            req.add_header("Content-Type", ctype)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as r:
                status, raw = r.status, r.read()
        except urllib.error.HTTPError as e:
            status, raw = e.code, e.read()
        try:
            return status, json.loads(raw)
        except ValueError:
            return status, raw.decode("utf-8", "replace")

    def get(self, path):
        status, body = self.call("GET", path)
        if status != 200:
            raise RuntimeError(f"GET {path}: {status} {body}")
        return body

    def wait_up(self, seconds=60.0):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                return self.get("/api/node")
            except (OSError, RuntimeError):
                time.sleep(0.5)
        raise RuntimeError(f"the node did not answer within {seconds:.0f} s")


def snapshot(node, folder):
    """What the node holds, as its API gives it: enough to put it back."""
    os.makedirs(folder, exist_ok=True)
    kept = {}
    for name in ("node", "firmware", "settings", "io_map", "modules", "devices", "signals"):
        kept[name] = node.get("/api/" + name)
    mods = kept["modules"]
    kept["programs"] = {m["name"]: node.get("/api/modules/" + m["name"]) for m in mods}
    with open(os.path.join(folder, "snapshot.json"), "w") as f:
        json.dump(kept, f, indent=1)
    return kept


def save_map(node, text, wait=120.0):
    """Check the map from the node's own port, then save it (the node restarts)."""
    if node.get("/api/io_map").get("text") == text:
        return "unchanged"
    status, body = node.call("POST", "/api/io_map/check", text)
    if status != 202:
        raise RuntimeError(f"check refused: {status} {body}")
    end = time.monotonic() + wait
    while True:
        check = node.get("/api/io_map/check")
        if check.get("state") == "done":
            break
        if time.monotonic() > end:
            raise RuntimeError(f"the check did not finish: {check}")
        time.sleep(1.0)
    if not check.get("may_save"):
        bad = [d for d in check.get("devices", []) if d.get("state") != "answered"]
        raise RuntimeError(f"the check did not pass: {bad}")
    status, body = node.call("PUT", "/api/io_map", text)
    if status != 200:
        raise RuntimeError(f"save refused: {status} {body}")
    time.sleep(2.0)
    node.wait_up()
    if node.get("/api/io_map").get("text") != text:
        raise RuntimeError("the node came back with another map")
    return "saved"


def deploy(node, name, source):
    status, body = node.call("PUT", "/api/modules/" + name, source)
    if status not in (200, 201):
        raise RuntimeError(f"deploy refused: {status} {body}")
    return body


# ------------------------------------------------------ simulated devices


def retransmits(conn):
    """Packets this machine sent again on `conn`: a reply the node did not
    acknowledge, which is a frame it lost. macOS only (TCP_CONNECTION_INFO,
    the 64-bit counter at byte 104 of struct tcp_connection_info); 0 where
    the option is not there.
    """
    try:
        info = conn.getsockopt(socket.IPPROTO_TCP, 0x106, 112)
    except OSError:
        return 0
    return struct.unpack_from("<Q", info, 104)[0] if len(info) >= 112 else 0


class SimDevice:
    """A Modbus TCP server whose inputs are its own outputs.

    Discrete input n reads what coil n was last written, and input register
    n what holding register n was: a valve with its feedback, with no delay
    of its own, so the time a probe measures through it is the Skipper's and
    the wire's. `mode`: up, refuse (not listening: a connect is reset) or
    silent (listening, never answering: a request times out).
    """

    def __init__(self, addr, port):
        self.addr, self.port = addr, port
        self.coils = [False] * 64
        self.hr = [0] * 64
        self.mode = "up"
        self.listener = None
        self.conns = set()
        self.requests = 0
        self.connects = 0
        self.last = None
        self.gap_max = 0.0
        self.gap_sum = 0.0
        self.gaps = 0
        self.resent_closed = 0

    def listen(self, sel):
        s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind((self.addr, self.port))
        s.listen(4)
        s.setblocking(False)
        self.listener = s
        sel.register(s, selectors.EVENT_READ, (self, None))

    def unlisten(self, sel):
        for c in list(self.conns):
            self.drop(sel, c)
        if self.listener is not None:
            sel.unregister(self.listener)
            self.listener.close()
            self.listener = None

    def drop(self, sel, conn):
        self.resent_closed += retransmits(conn)
        self.conns.discard(conn)
        try:
            sel.unregister(conn)
        except (KeyError, ValueError):
            pass
        conn.close()
        self.last = None

    def answer(self, pdu):
        fc = pdu[0]
        if fc in (1, 2) and len(pdu) == 5:
            start, qty = struct.unpack(">HH", pdu[1:5])
            bits = self.coils[start : start + qty]
            out = bytearray((qty + 7) // 8)
            for i, on in enumerate(bits):
                if on:
                    out[i // 8] |= 1 << (i % 8)
            return bytes([fc, len(out)]) + bytes(out)
        if fc in (3, 4) and len(pdu) == 5:
            start, qty = struct.unpack(">HH", pdu[1:5])
            regs = self.hr[start : start + qty]
            return bytes([fc, 2 * len(regs)]) + b"".join(struct.pack(">H", r) for r in regs)
        if fc == 5 and len(pdu) == 5:
            start, value = struct.unpack(">HH", pdu[1:5])
            self.coils[start] = value == 0xFF00
            return pdu
        if fc == 6 and len(pdu) == 5:
            start, value = struct.unpack(">HH", pdu[1:5])
            self.hr[start] = value
            return pdu
        if fc == 15 and len(pdu) >= 6:
            start, qty = struct.unpack(">HH", pdu[1:5])
            for i in range(qty):
                self.coils[start + i] = bool(pdu[6 + i // 8] >> (i % 8) & 1)
            return pdu[:5]
        if fc == 16 and len(pdu) >= 6:
            start, qty = struct.unpack(">HH", pdu[1:5])
            for i in range(qty):
                self.hr[start + i] = struct.unpack(">H", pdu[6 + 2 * i : 8 + 2 * i])[0]
            return pdu[:5]
        return bytes([fc | 0x80, 1])

    def feed(self, sel, conn):
        try:
            data = conn.recv(1024)
        except OSError:
            data = b""
        if not data:
            self.drop(sel, conn)
            return
        if self.mode == "silent":
            return
        now = time.monotonic()
        # A node sends one request and waits: a segment is one whole frame.
        while len(data) >= 8:
            tid, _proto, length, unit = struct.unpack(">HHHB", data[:7])
            frame, data = data[7 : 6 + length], data[6 + length :]
            reply = self.answer(frame)
            try:
                conn.sendall(struct.pack(">HHHB", tid, 0, len(reply) + 1, unit) + reply)
            except OSError:
                self.drop(sel, conn)
                return
            self.requests += 1
            # A round of the node's is one read of the discrete inputs, so
            # the time between two of them is how often this device is polled.
            if frame[:1] == b"\x02":
                if self.last is not None:
                    gap = now - self.last
                    self.gap_max = max(self.gap_max, gap)
                    self.gap_sum += gap
                    self.gaps += 1
                self.last = now

    def take_stats(self):
        out = {
            "mode": self.mode,
            "connects": self.connects,
            "requests": self.requests,
            "resent": self.resent_closed + sum(retransmits(c) for c in self.conns),
            "round_max_ms": round(self.gap_max * 1000, 2),
            "round_mean_ms": round(self.gap_sum / self.gaps * 1000, 2) if self.gaps else None,
        }
        self.gap_max = self.gap_sum = 0.0
        self.gaps = 0
        return out


def run_sim(args):
    sel = selectors.DefaultSelector()
    if not 1 <= args.port <= 65536 - max(1, args.count):
        raise SystemExit(f"--port: {args.port} leaves no room for {args.count} device(s) under 65536")
    devices = [SimDevice(a, p) for a, p in endpoints(args.where, args.count, args.port)]
    for d in devices:
        d.listen(sel)
    print(f"sim: {len(devices)} device(s), {devices[0].addr}:{devices[0].port} .. {devices[-1].addr}:{devices[-1].port}", flush=True)
    control = args.control
    stats_at = time.monotonic() + args.stats_every
    seen_control = None
    out = open(args.stats, "a") if args.stats else None
    while True:
        for key, _ in sel.select(timeout=0.2):
            dev, conn = key.data
            if conn is None:
                c, _ = key.fileobj.accept()
                c.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                c.setblocking(True)
                dev.conns.add(c)
                dev.connects += 1
                sel.register(c, selectors.EVENT_READ, (dev, c))
            else:
                dev.feed(sel, conn)
        # The control file says which devices are away: {"refuse": [9, 10], "silent": [11]}.
        if control and os.path.exists(control):
            stamp = os.stat(control).st_mtime_ns
            if stamp != seen_control:
                seen_control = stamp
                try:
                    want = json.load(open(control))
                except ValueError:
                    want = None
                if want is not None:
                    for i, d in enumerate(devices, start=1):
                        mode = "refuse" if i in want.get("refuse", []) else "silent" if i in want.get("silent", []) else "up"
                        if mode == d.mode:
                            continue
                        if mode == "refuse":
                            d.unlisten(sel)
                        elif d.listener is None:
                            d.listen(sel)
                        if mode == "silent":
                            # Sockets already open stop answering; they stay open.
                            pass
                        d.mode = mode
                    print("sim: " + " ".join(f"{i}:{d.mode}" for i, d in enumerate(devices, start=1)), flush=True)
        if out and time.monotonic() >= stats_at:
            stats_at += args.stats_every
            row = {"t": time.time(), "devices": {f"{d.addr}:{d.port}": d.take_stats() for d in devices}}
            out.write(json.dumps(row) + "\n")
            out.flush()


# ------------------------------------------------------- map and program

REAL = {
    # The MDrive is read and never driven: no `out` line, so its output
    # assembly stays zero (enable 0), as the bench map leaves it.
    "mdrive": {
        "device": "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
        "points": ["in  drv_moving bool drive in:0.1", "in  drv_pos int drive in:4:i32"],
        "loops": [],
    },
    # The E1213 reports its outputs' state in its input assembly (byte 50),
    # so DO-00 loops back with nothing wired: the unit's own echo, not its
    # terminals. A node maps bools in an assembly's first four bytes only,
    # so the byte is read as a number and its bit 0 taken in the program.
    "e1213": {
        "device": "device moxa enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100",
        "points": ["out moxa_o bool moxa do:0", "in  moxa_s int moxa in:50:u8"],
        "loops": [("moxa", "moxa_o", "moxa_s : INT;", "(moxa_s MOD 2) = 1")],
    },
    # The IMPACT67 with pin 4 of port 0 an output and every other channel an
    # input. Its input bits do not follow its outputs, so the loop needs the
    # M12 jumper from port 0 pin 4 to port 1 pin 4 (--murr-jumper); without
    # it the block is driven and read, and its loop is left out.
    "murr": {
        "device": "device i67 enip-io {addr} config=109 config_data=000100 o2t=35:2 t2o=117:8 rpi_ms=10",
        "points": ["out i67_o bool i67 out:0.0", "in  i67_i bool i67 in:0.1"],
        "loops": [("i67", "i67_o", "i67_i : BOOL;", "i67_i")],
    },
}

LOOP_FB = """FUNCTION_BLOCK LoopProbe
VAR_INPUT
seen : BOOL;
arm : BOOL;
END_VAR
VAR_OUTPUT
cmd : BOOL;
done : BOOL;
scans : DINT;
lost : DINT;
worst : DINT;
END_VAR
VAR
waiting : BOOL;
t : DINT;
dwell : DINT;
turn : DINT;
END_VAR
done := FALSE;
IF waiting THEN
t := t + 1;
IF seen = cmd THEN
scans := t;
IF arm AND t > worst THEN worst := t; END_IF;
done := arm;
waiting := FALSE;
turn := turn + 1;
dwell := 1 + (turn MOD 7);
ELSIF t >= 300 THEN
IF arm THEN lost := lost + 1; END_IF;
waiting := FALSE;
dwell := 50;
END_IF;
ELSIF dwell > 0 THEN
dwell := dwell - 1;
ELSE
cmd := NOT cmd;
t := 0;
waiting := TRUE;
END_IF;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Tally
VAR_INPUT
k : DINT;
END_VAR
VAR_OUTPUT
n : DINT;
worst : DINT;
h1 : DINT;
h2 : DINT;
h3 : DINT;
h4 : DINT;
h5 : DINT;
h10 : DINT;
h20 : DINT;
hmore : DINT;
END_VAR
n := n + 1;
IF k > worst THEN worst := k; END_IF;
IF k <= 1 THEN h1 := h1 + 1;
ELSIF k = 2 THEN h2 := h2 + 1;
ELSIF k = 3 THEN h3 := h3 + 1;
ELSIF k = 4 THEN h4 := h4 + 1;
ELSIF k = 5 THEN h5 := h5 + 1;
ELSIF k <= 10 THEN h10 := h10 + 1;
ELSIF k <= 20 THEN h20 := h20 + 1;
ELSE hmore := hmore + 1;
END_IF;
END_FUNCTION_BLOCK
"""

# Histogram bins of a loop time, in scans: 1, 2, 3, 4, 5, 6..10, 11..20, more.
BINS = ["h1", "h2", "h3", "h4", "h5", "h10", "h20", "hmore"]


WARM_SCANS = 3000
SLOT = 8140  # program and map together (helmsman-nodecore program::MAX_SOURCE)


def generate(real, sims, murr_addr=None, murr_jumper=False, fill=True, where="aliases"):
    """(map text, program text, [loop names]) of a rung: as many points as
    the point cap and the program slot both allow."""
    cap = MAX_POINTS if fill else 0
    while True:
        text, program, loops = generate_capped(real, sims, murr_addr, murr_jumper, cap, where)
        if len(text) + len(program) <= SLOT or cap <= 0:
            return text, program, loops
        cap -= 2


def generate_capped(real, sims, murr_addr, murr_jumper, cap, where):
    lines, loops = [], []
    points = 0
    for name in real:
        spec = REAL[name]
        if name == "murr" and not murr_addr:
            raise SystemExit("murr: give --murr ADDR")
        lines.append(spec["device"].format(addr=murr_addr))
        pts = list(spec["points"])
        lp = list(spec["loops"])
        if name == "murr" and not murr_jumper:
            lp = []
        lines += pts
        points += len(pts)
        loops += lp
    n_dev = len(real) + sims
    if n_dev > MAX_DEVICES:
        raise SystemExit(f"{n_dev} devices: a node drives at most {MAX_DEVICES}")
    load = []
    for i, (addr, port) in enumerate(endpoints(where, sims), start=1):
        d = f"s{i:02d}"
        lines.append(f"device {d} modbus-tcp {addr}:{port}")
        lines.append(f"out {d}_o bool {d} coil:0")
        lines.append(f"in  {d}_i bool {d} di:0")
        points += 2
        loops.append((d, f"{d}_o", f"{d}_i : BOOL;", f"{d}_i"))
    # Fill to the point cap with a valve and its feedback, then a register
    # and its echo, a device in turn: the image a full machine moves.
    if sims:
        kinds = [
            ("out {d}_v bool {d} coil:1", "in  {d}_f bool {d} di:1"),
            ("out {d}_w int {d} hr:0:u16", "in  {d}_r int {d} ir:0:u16"),
        ]
        for out_line, in_line in kinds:
            for i in range(1, sims + 1):
                if points + 2 > cap:
                    break
                d = f"s{i:02d}"
                lines += [out_line.format(d=d), in_line.format(d=d)]
                load.append((d, out_line.split()[2] == "bool"))
                points += 2
    text = "\n".join(lines) + "\n"

    ins = [decl for _, _, decl, _ in loops]
    outs = [f"{o} : BOOL;" for _, o, _, _ in loops]
    for d, is_bool in load:
        if is_bool:
            ins.append(f"{d}_f : BOOL;")
            outs.append(f"{d}_v : BOOL;")
        else:
            ins.append(f"{d}_r : INT;")
            outs.append(f"{d}_w : INT;")
    outs += ["n : DINT;", "lost : DINT;", "worst : DINT;"] + [f"{b} : DINT;" for b in BINS]
    outs += [f"w_{d} : DINT;" for d, _, _, _ in loops]
    # Nothing counts for the first 30 s: the devices are dialled one every
    # 2 s after a restart, and a deploy stalls the scans after it.
    body = ["tick := tick + 1;", f"arm := tick > {WARM_SCANS};", "lost := 0;"]
    for d, o, _, seen in loops:
        body += [
            f"p_{d}(seen := {seen}, arm := arm);",
            f"{o} := p_{d}.cmd;",
            f"lost := lost + p_{d}.lost;",
            f"w_{d} := p_{d}.worst;",
            f"IF p_{d}.done THEN ta(k := p_{d}.scans); END_IF;",
        ]
    body += ["n := ta.n;", "worst := ta.worst;"] + [f"{b} := ta.{b};" for b in BINS]
    # The load: every valve follows a slow square wave, every register the
    # tick, so each scan writes the whole image.
    body += ["sq := (tick / 25) MOD 2 = 0;", "rg := DINT_TO_INT(tick MOD 30000);"]
    for d, is_bool in load:
        body.append(f"{d}_v := sq;" if is_bool else f"{d}_w := rg;")
    program = (
        LOOP_FB
        + "\nPROGRAM main\nVAR_INPUT\n"
        + "\n".join(ins)
        + "\nEND_VAR\nVAR_OUTPUT\n"
        + "\n".join(outs)
        + "\nEND_VAR\nVAR\ntick : DINT;\narm : BOOL;\nsq : BOOL;\nrg : INT;\nta : Tally;\n"
        + "\n".join(f"p_{d} : LoopProbe;" for d, _, _, _ in loops)
        + "\nEND_VAR\n"
        + "\n".join(body)
        + "\nEND_PROGRAM\n"
    )
    return text, program, [d for d, _, _, _ in loops]


AXIS_FB = """FUNCTION_BLOCK Axis
VAR_INPUT
go : BOOL;
moving : BOOL;
pos : DINT;
err : INT;
END_VAR
VAR_OUTPUT
enable : BOOL;
vmax : UDINT;
cur : INT;
slew : DINT;
busy : BOOL;
moves : DINT;
END_VAR
VAR
step : INT;
t : TON;
END_VAR
t(IN := step = 2, PT := T#150ms);
CASE step OF
0:
  enable := FALSE;
  slew := 0;
  busy := FALSE;
  IF go AND err = 0 THEN step := 1; END_IF;
1:
  busy := TRUE;
  enable := TRUE;
  cur := 60;
  vmax := 250000;
  slew := 40000;
  IF moving THEN step := 2; END_IF;
2:
  IF t.Q THEN step := 3; END_IF;
3:
  enable := FALSE;
  slew := 0;
  IF NOT moving THEN
    moves := moves + 1;
    step := 0;
  END_IF;
END_CASE;
END_FUNCTION_BLOCK
"""


def generate_machine(real, where, axes=16, sensors=32, valves=25):
    """The machine PERFORMANCE.md asks about: `axes` drives of seven points
    each, a block of `sensors` inputs and a terminal of `valves`, with one
    program sequencing them. Over a stock Skipper's caps (16 devices, 96
    points, the 8 KiB slot): for a build that raises them.

    Each drive is a simulated Modbus device whose `moving` follows `enable`
    and whose position and fault read back what was written, so an axis
    indexes for ever and its enable-to-moving time is the loop measured.
    """
    lines, ins, outs, body, insts = [], [], [], [], []
    for name in real:
        spec = REAL[name]
        lines.append(spec["device"].format(addr=None))
        lines += spec["points"]
    ends = endpoints(where, axes + 2)
    for i in range(1, axes + 1):
        a, (addr, port) = f"a{i:02d}", ends[i - 1]
        lines += [
            f"device {a} modbus-tcp {addr}:{port}",
            f"in  {a}_mov bool {a} di:0",
            f"in  {a}_pos int {a} ir:0:i32",
            f"in  {a}_err int {a} ir:2:u16",
            f"out {a}_en bool {a} coil:0",
            f"out {a}_vmax int {a} hr:0:u32",
            f"out {a}_cur int {a} hr:4:u16",
            f"out {a}_slew int {a} hr:6:i32",
        ]
        ins += [f"{a}_mov : BOOL;", f"{a}_pos : DINT;", f"{a}_err : INT;"]
        outs += [f"{a}_en : BOOL;", f"{a}_vmax : UDINT;", f"{a}_cur : INT;", f"{a}_slew : DINT;", f"w_{a} : DINT;"]
        insts += [f"x_{a} : Axis;", f"p_{a} : LoopProbe;"]
        # An axis goes when the one before it is done; its enable is the
        # probe's command while it is idle, so the loop is timed every scan
        # the axis allows.
        prev = f"x_a{(i - 2) % axes + 1:02d}"
        body += [
            f"x_{a}(go := NOT {prev}.busy, moving := {a}_mov, pos := {a}_pos, err := {a}_err);",
            f"p_{a}(seen := {a}_mov, arm := arm);",
            f"{a}_en := p_{a}.cmd;",
            f"{a}_vmax := x_{a}.vmax;",
            f"{a}_cur := x_{a}.cur;",
            f"{a}_slew := x_{a}.slew;",
            f"lost := lost + p_{a}.lost;",
            f"w_{a} := p_{a}.worst;",
            f"IF p_{a}.done THEN ta(k := p_{a}.scans); END_IF;",
        ]
    addr, port = ends[axes]
    lines.append(f"device sen modbus-tcp {addr}:{port}")
    for n in range(sensors):
        lines.append(f"in  s{n:02d} bool sen di:{n}")
        ins.append(f"s{n:02d} : BOOL;")
    addr, port = ends[axes + 1]
    lines.append(f"device vlv modbus-tcp {addr}:{port}")
    for n in range(valves):
        lines.append(f"out v{n:02d} bool vlv coil:{n}")
        outs.append(f"v{n:02d} : BOOL;")
        # A valve opens on its sensor or on the sequence's turn.
        body.append(f"v{n:02d} := s{n:02d} OR ((tick / 50) MOD {valves} = {n});")
    outs += ["n : DINT;", "lost : DINT;", "worst : DINT;"] + [f"{b} : DINT;" for b in BINS]
    body = ["tick := tick + 1;", f"arm := tick > {WARM_SCANS};", "lost := 0;"] + body
    body += ["n := ta.n;", "worst := ta.worst;"] + [f"{b} := ta.{b};" for b in BINS]
    text = "\n".join(lines) + "\n"
    program = (
        LOOP_FB
        + "\n"
        + AXIS_FB
        + "\nPROGRAM main\nVAR_INPUT\n"
        + "\n".join(ins)
        + "\nEND_VAR\nVAR_OUTPUT\n"
        + "\n".join(outs)
        + "\nEND_VAR\nVAR\ntick : DINT;\narm : BOOL;\nta : Tally;\n"
        + "\n".join(insts)
        + "\nEND_VAR\n"
        + "\n".join(body)
        + "\nEND_PROGRAM\n"
    )
    return text, program, [f"a{i:02d}" for i in range(1, axes + 1)]


def run_gen(args):
    real = [r for r in args.real.split(",") if r]
    if args.machine:
        text, program, loops = generate_machine(real, args.where)
    else:
        text, program, loops = generate(real, args.sims, args.murr, args.murr_jumper, not args.no_fill, args.where)
    os.makedirs(args.out, exist_ok=True)
    with open(os.path.join(args.out, "io.map"), "w") as f:
        f.write(text)
    with open(os.path.join(args.out, "main.st"), "w") as f:
        f.write(program)
    devices = sum(1 for line in text.splitlines() if line.startswith("device "))
    points = sum(1 for line in text.splitlines() if line.startswith(("in ", "out ")))
    print(f"{args.out}: {devices} device(s), {points} point(s), map {len(text)} B, program {len(program)} B, "
          f"together {len(text) + len(program)} B of {SLOT}; loops: {' '.join(loops) or 'none'}")


# ------------------------------------------------------------ the bench


def run_snapshot(args):
    kept = snapshot(Node(args.node), args.out)
    names = ", ".join(f"{n} ({len(m['source'])} B)" for n, m in kept["programs"].items()) or "no program"
    print(f"{args.out}: map {len(kept['io_map']['text'])} B, {names}")


def run_load(args):
    node = Node(args.node)
    if not node.token:
        raise SystemExit("set NODE_TOKEN")
    text = open(os.path.join(args.rung, "io.map")).read()
    program = open(os.path.join(args.rung, "main.st")).read()
    print("map:", save_map(node, text))
    print("program:", deploy(node, "main", program))


def sample(node):
    mods = node.get("/api/modules")
    info = node.get("/api/node")
    devs = node.get("/api/devices")
    # A program's ports are listed in capitals, the map's points as written.
    sig = {s["name"].lower(): s["value"] for s in node.get("/api/signals")}
    m = mods[0] if mods else {}
    return {
        "t": time.time(),
        "uptime_ms": info.get("uptime_ms"),
        "heap": info.get("heap"),
        "stats": m.get("stats"),
        "timing": m.get("timing"),
        "state": (m.get("status") or {}).get("state"),
        "devices": {d["name"]: d["state"] for d in devs},
        "probe": {k: sig.get(k) for k in ["n", "lost", "worst"] + BINS},
        "worst_by": {k[2:]: v for k, v in sig.items() if k.startswith("w_")},
    }


def run_watch(args):
    node = Node(args.node, timeout=3.0)
    path = os.path.join(args.rung, "samples.jsonl")
    end = time.monotonic() + args.seconds
    missed = 0
    with open(path, "a") as out:
        nxt = time.monotonic()
        while time.monotonic() < end:
            t0 = time.monotonic()
            try:
                row = sample(node)
                row["api_ms"] = round((time.monotonic() - t0) * 1000, 1)
            except (OSError, RuntimeError, ValueError) as e:
                missed += 1
                row = {"t": time.time(), "error": str(e)[:200]}
            out.write(json.dumps(row) + "\n")
            out.flush()
            nxt += args.every
            time.sleep(max(0.0, nxt - time.monotonic()))
    print(f"{path}: watched {args.seconds:.0f} s, {missed} sample(s) unanswered")


def run_hammer(args):
    """N connections asking the API as fast as it answers."""
    stop = time.monotonic() + args.seconds
    counts = [0] * args.connections
    slow = [0.0] * args.connections
    errors = [0] * args.connections
    paths = ["/api/signals", "/api/modules", "/api/devices", "/api/io_map", "/api/node"]

    def work(i):
        node = Node(args.node, timeout=5.0)
        k = 0
        while time.monotonic() < stop:
            t0 = time.monotonic()
            try:
                node.get(paths[k % len(paths)])
                counts[i] += 1
            except (OSError, RuntimeError, ValueError):
                errors[i] += 1
            slow[i] = max(slow[i], time.monotonic() - t0)
            k += 1

    threads = [threading.Thread(target=work, args=(i,), daemon=True) for i in range(args.connections)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    total = sum(counts)
    print(json.dumps({
        "hammer_seconds": args.seconds,
        "connections": args.connections,
        "requests": total,
        "per_second": round(total / args.seconds, 1),
        "errors": sum(errors),
        "slowest_ms": round(max(slow) * 1000, 1),
    }))


def run_sink(args):
    """A bench build (NODE_BENCH=1) sends its report line here every second."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((args.bind, args.port))
    with open(args.out, "a") as out:
        while True:
            data, _ = sock.recvfrom(2048)
            # The node's text is data: control characters out, one line a datagram.
            text = "".join(c for c in data.decode("utf-8", "replace") if c.isprintable())
            out.write(f"{time.time():.3f} {text}\n")
            out.flush()


def run_report(args):
    rows = [json.loads(line) for line in open(os.path.join(args.rung, "samples.jsonl"))]
    good = [r for r in rows if "error" not in r]
    if not good:
        raise SystemExit("no answered sample")
    first, last = good[0], good[-1]
    # The node's timing is the newest 128 scans (1.28 s): sampled once a
    # second, the largest window maximum is the run's maximum.
    exec_max = max(r["timing"]["exec_us"]["max"] for r in good if r.get("timing"))
    late_max = max(r["timing"]["late_us"]["max"] for r in good if r.get("timing"))
    exec_mean = sum(r["timing"]["exec_us"]["mean"] for r in good if r.get("timing")) / len(good)
    stats0, stats1 = first["stats"], last["stats"]
    probe0, probe1 = first["probe"], last["probe"]
    hist = {b: (probe1.get(b) or 0) - (probe0.get(b) or 0) for b in BINS}
    n = sum(hist.values())
    names = set()
    for r in good:
        names.update(r["devices"])
    down = {d: sum(1 for r in good if r["devices"].get(d) != "up") for d in sorted(names)}
    out = {
        "rung": os.path.basename(os.path.normpath(args.rung)),
        "seconds": round(last["t"] - first["t"]),
        "samples": len(good),
        "unanswered": len(rows) - len(good),
        "scans": stats1["scans"] - stats0["scans"],
        "late_scans": stats1["overruns"] - stats0["overruns"],
        "exec_us": {"mean": round(exec_mean, 1), "max": exec_max},
        "late_us_max": late_max,
        "loops": n,
        "loop_ms": {
            "worst": (probe1.get("worst") or 0) * SCAN_MS,
            "hist_scans": hist,
            "lost": (probe1.get("lost") or 0) - (probe0.get("lost") or 0),
        },
        "worst_by_device_ms": {k: v * SCAN_MS for k, v in last["worst_by"].items()},
        "heap_used_max": max(r["heap"]["used"] for r in good),
        "heap_peak": last["heap"]["peak"],
        "heap_external_used_max": max((r["heap"].get("external") or {}).get("used", 0) for r in good),
        "samples_down_by_device": {d: c for d, c in down.items() if c},
        "api_ms_max": max(r["api_ms"] for r in good),
    }
    out["loop_pct"] = {
        "one_scan": round(100 * hist["h1"] / max(1, n), 2),
        "over_20_scans": round(100 * hist["hmore"] / max(1, n), 3),
    }
    out["late_scans_pct"] = round(100 * out["late_scans"] / max(1, out["scans"]), 3)
    sim = sim_summary(args.rung, first["t"], last["t"])
    if sim:
        out["sim"] = sim
    text = json.dumps(out, indent=1)
    with open(os.path.join(args.rung, "report.json"), "w") as f:
        f.write(text + "\n")
    print(text)


def sim_summary(rung, t0, t1):
    """The simulated devices' side of a rung, from the lines `sim --stats`
    wrote while it was watched: replies sent again, connections, poll rounds."""
    path = os.path.join(rung, "sim.jsonl")
    if not os.path.exists(path) or not os.path.getsize(path):
        return None
    rows = [json.loads(line) for line in open(path)]
    win = [r for r in rows if t0 <= r["t"] <= t1 + 11] or rows
    first, last = win[0]["devices"], win[-1]["devices"]
    req = sum(last[k]["requests"] - first[k]["requests"] for k in last)
    res = sum(last[k]["resent"] - first[k]["resent"] for k in last)
    con = sum(last[k]["connects"] - first[k]["connects"] for k in last)
    up = [k for k in last if last[k]["mode"] == "up"]
    means = [r["devices"][k]["round_mean_ms"] for r in win for k in up if r["devices"][k]["round_mean_ms"]]
    return {
        "requests": req,
        "resent_pct": round(100 * res / max(1, req), 3),
        "reconnects": con,
        "round_mean_ms": round(sum(means) / max(1, len(means)), 2),
        "round_max_ms": max((r["devices"][k]["round_max_ms"] for r in win for k in up), default=0),
    }


def dig(obj, path):
    for key in path.split("."):
        obj = obj[key]
    return obj


def run_check(args):
    """A rung's report against its pass lines: exit 1 when one is crossed.

    The baseline file holds, a rung, `max` and `min`: a dotted path into
    report.json and the limit. A rung the file does not name is an error,
    so a new rung cannot pass by having no line."""
    try:
        report = json.load(open(os.path.join(args.rung, "report.json")))
        rungs = json.load(open(args.baseline))["rungs"]
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise SystemExit(f"check: cannot read the report or the pass lines: {e!r}")
    name = args.name or report["rung"]
    lines = rungs.get(name)
    if not isinstance(lines, dict) or not (lines.get("max") or lines.get("min")):
        raise SystemExit(f"{args.baseline}: no pass lines for rung {name}")
    if report["seconds"] < lines.get("seconds_min", 0):
        raise SystemExit(f"{name}: watched {report['seconds']} s, the pass lines want {lines['seconds_min']} s")
    failed = 0
    for kind, worse in (("max", lambda got, lim: got > lim), ("min", lambda got, lim: got < lim)):
        for path, limit in sorted(lines.get(kind, {}).items()):
            try:
                got = dig(report, path)
            except (KeyError, TypeError, IndexError):
                got = None
            # A line only holds a number to a number: anything else fails it.
            numbers = all(isinstance(x, (int, float)) and not isinstance(x, bool) for x in (got, limit))
            bad = not numbers or worse(got, limit)
            failed += bad
            print(f"  {'FAIL' if bad else 'ok  '} {name} {path} = {got} ({kind} {limit})")
    print(f"{name}: {'FAILED ' + str(failed) + ' pass line(s)' if failed else 'within its pass lines'}")
    if failed:
        sys.exit(1)


def run_restore(args):
    node = Node(args.node)
    if not node.token:
        raise SystemExit("set NODE_TOKEN")
    kept = json.load(open(os.path.join(args.snapshot, "snapshot.json")))
    # The program first: against the bench map its points are unbound, so it
    # moves nothing until its own map is back.
    for name, mod in kept["programs"].items():
        print("program", name + ":", deploy(node, name, mod["source"]))
    print("map:", save_map(node, kept["io_map"]["text"]))
    now = node.get("/api/io_map")["text"] == kept["io_map"]["text"]
    src = all(node.get("/api/modules/" + n)["source"] == m["source"] for n, m in kept["programs"].items())
    print("restored: map", "ok" if now else "DIFFERS", "program", "ok" if src else "DIFFERS")
    if not (now and src):
        sys.exit(1)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    s = sub.add_parser("sim")
    s.add_argument("--count", type=int, default=13)
    s.add_argument("--where", default="aliases", help="aliases, or ports:ADDR (see endpoints)")
    s.add_argument("--port", type=int, default=SIM_PORT, help="the first device's port (gen writes maps for the default)")
    s.add_argument("--control", help="a JSON file naming the devices that are away")
    s.add_argument("--stats", help="append a line of each device's poll gaps here")
    s.add_argument("--stats-every", type=float, default=10.0)
    s.set_defaults(fn=run_sim)

    s = sub.add_parser("gen")
    s.add_argument("--real", default="", help="comma list of mdrive, e1213, murr")
    s.add_argument("--sims", type=int, default=0)
    s.add_argument("--where", default="aliases", help="aliases, or ports:ADDR (as sim)")
    s.add_argument("--murr", help="the IMPACT67's address")
    s.add_argument("--murr-jumper", action="store_true", help="port 0 pin 4 is wired to port 1 pin 4")
    s.add_argument("--no-fill", action="store_true", help="only the loop points, not the point cap")
    s.add_argument("--machine", action="store_true", help="16 axes, 32 sensors, 25 valves: over a stock Skipper's caps")
    s.add_argument("--out", required=True)
    s.set_defaults(fn=run_gen)

    s = sub.add_parser("snapshot")
    s.add_argument("--node", default=os.environ.get("NODE", "192.168.33.56"))
    s.add_argument("--out", required=True)
    s.set_defaults(fn=run_snapshot)

    for name, fn in (("load", run_load), ("watch", run_watch), ("report", run_report), ("hammer", run_hammer), ("restore", run_restore)):
        s = sub.add_parser(name)
        s.add_argument("--node", default=os.environ.get("NODE", "192.168.33.56"))
        if name in ("load", "watch", "report"):
            s.add_argument("--rung", required=True, help="the rung's folder (gen --out)")
        if name in ("watch", "hammer"):
            s.add_argument("--seconds", type=float, default=600.0)
        if name == "watch":
            s.add_argument("--every", type=float, default=1.0)
        if name == "hammer":
            s.add_argument("--connections", type=int, default=2)
        if name == "restore":
            s.add_argument("--snapshot", required=True, help="a folder snapshot wrote")
        s.set_defaults(fn=fn)

    s = sub.add_parser("check")
    s.add_argument("--rung", required=True, help="the rung's folder, with its report.json")
    s.add_argument("--baseline", required=True, help="the pass lines (JSON)")
    s.add_argument("--name", help="the rung's name in the baseline (default: the report's)")
    s.set_defaults(fn=run_check)

    s = sub.add_parser("sink")
    s.add_argument("--bind", default="192.168.33.10")
    s.add_argument("--port", type=int, default=9514)
    s.add_argument("--out", required=True)
    s.set_defaults(fn=run_sink)

    args = p.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
