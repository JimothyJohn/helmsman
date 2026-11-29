#!/usr/bin/env bash
# The Skipper capacity ladder (PERFORMANCE.md, "The test procedure"): load
# a Skipper rung by rung, from the real bench devices alone to sixteen
# devices, then with half of them away and with the API hammered, and write
# each rung's numbers to target/bench/<run>/<rung>/report.json.
#
# Usage: NODE_TOKEN=... scripts/node-capacity-ladder.sh [rung ...]
#
#   NODE         the Skipper (default 192.168.33.56)
#   NODE_TOKEN   its API token (never printed)
#   REAL         the real devices in every rung: comma list of mdrive, e1213,
#                murr (default mdrive,e1213). The MDrive is read and never
#                driven. The E1213's DO-00 and the IMPACT67's port 0 pin 4
#                SWITCH: nothing may be wired to them that must not.
#   MURR         the IMPACT67's address, when REAL names murr
#   MURR_JUMPER  1 when an M12 jumper joins port 0 pin 4 to port 1 pin 4:
#                the block's loop is then measured through its terminals
#   WHERE        aliases (192.168.34.1.., a hand-off adds them to en0) or
#                ports:ADDR (default ports:192.168.33.10)
#   SECONDS      seconds a rung is watched (default 600)
#   RUN          the run's name (default the UTC time)
#   SINK         1 with a bench build on the Skipper (NODE_BENCH=1): keep
#                its one-a-second report lines beside each rung
#   BASELINE     a file of pass lines (scripts/node-capacity-baseline.json):
#                each rung is checked against it, and the run exits 1 after
#                the last rung when one crossed a line
#
# Rungs, all by default: real sim4 sim8 sim16 refuse silent hammer.
# The Skipper's own map and program are saved before the first rung
# (target/bench/<run>/original) and put back after the last, or by:
#   scripts/node-capacity-bench.py restore --snapshot target/bench/<run>/original
set -euo pipefail
cd "$(dirname "$0")/.."
[ -n "${NODE_TOKEN:-}" ] || { echo "set NODE_TOKEN to the API token of the Skipper" >&2; exit 1; }
export NODE="${NODE:-192.168.33.56}"
real="${REAL:-mdrive,e1213}"
where="${WHERE:-ports:192.168.33.10}"
seconds="${SECONDS_PER_RUNG:-${SECONDS_RUNG:-600}}"
run="${RUN:-}"
[ -n "$run" ] || run=$(date -u +%Y%m%dT%H%M%SZ)
base="target/bench/$run"
bench=(/usr/bin/python3 -I scripts/node-capacity-bench.py)
# How many real devices: the commas of the list, plus one.
commas="${real//[^,]/}"
n_real=$(( ${#commas} + 1 ))
full=$((16 - n_real))
mkdir -p "$base"

sim_pid=""
sink_pid=""
crossed=""
stop_sim() {
  # Wait for it: the next rung binds the same ports, and one started while
  # this was still closing its connections died "Address already in use"
  # (the first hammer rung of 2026-11-29).
  if [ -n "$sim_pid" ]; then
    kill "$sim_pid" 2>/dev/null || true
    wait "$sim_pid" 2>/dev/null || true
  fi
  sim_pid=""
}
cleanup() {
  stop_sim
  [ -n "$sink_pid" ] && kill "$sink_pid" 2>/dev/null || true
}
trap cleanup EXIT

if [ ! -f "$base/original/snapshot.json" ]; then
  "${bench[@]}" snapshot --out "$base/original"
fi
if [ "${SINK:-0}" = 1 ]; then
  "${bench[@]}" sink --out "$base/node-report.log" &
  sink_pid=$!
fi

# rung NAME SIMS [away-json] [hammer]
rung() {
  local name="$1" sims="$2" away="${3:-}" hammer="${4:-}"
  local dir="$base/$name"
  mkdir -p "$dir"
  echo "== $name: $n_real real + $sims simulated device(s) ${away:+away $away }${hammer:+hammered}"
  gen=("${bench[@]}" gen --real "$real" --sims "$sims" --where "$where" --out "$dir")
  [ -n "${MURR:-}" ] && gen+=(--murr "$MURR")
  [ "${MURR_JUMPER:-0}" = 1 ] && gen+=(--murr-jumper)
  "${gen[@]}"
  echo '{}' > "$dir/control.json"
  if [ "$sims" -gt 0 ]; then
    "${bench[@]}" sim --count "$sims" --where "$where" --control "$dir/control.json" --stats "$dir/sim.jsonl" > "$dir/sim.log" 2>&1 &
    sim_pid=$!
    sleep 1
    kill -0 "$sim_pid" 2>/dev/null || { cat "$dir/sim.log" >&2; exit 1; }
  fi
  "${bench[@]}" load --rung "$dir"
  # Every device answered the check; now some go away.
  [ -n "$away" ] && echo "$away" > "$dir/control.json"
  # The probe counts nothing for its first 30 s (WARM_SCANS).
  sleep 40
  local hammer_pid=""
  if [ -n "$hammer" ]; then
    "${bench[@]}" hammer --seconds "$seconds" --connections 2 > "$dir/hammer.json" &
    hammer_pid=$!
  fi
  date -u +%s > "$dir/watch-from"
  "${bench[@]}" watch --rung "$dir" --seconds "$seconds"
  [ -n "$hammer_pid" ] && wait "$hammer_pid"
  "${bench[@]}" report --rung "$dir" > /dev/null
  stop_sim
  if [ -n "${BASELINE:-}" ]; then
    "${bench[@]}" check --rung "$dir" --baseline "$BASELINE" || crossed="$crossed $name"
  fi
  /usr/bin/python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); print("  loops", r["loops"], "worst", r["loop_ms"]["worst"], "ms, lost", r["loop_ms"]["lost"], "| scan mean", r["exec_us"]["mean"], "max", r["exec_us"]["max"], "us, late max", r["late_us_max"], "us, late scans", r["late_scans"])' "$dir/report.json"
}

# The second half of the simulated devices, as a JSON list.
half=""
i=$((full / 2 + 1))
while [ "$i" -le "$full" ]; do
  half="$half${half:+, }$i"
  i=$((i + 1))
done
if [ "$#" -eq 0 ]; then
  set -- real sim4 sim8 sim16 refuse silent hammer
fi
for r in "$@"; do
  case "$r" in
    real) rung real 0 ;;
    sim4) rung sim4 4 ;;
    sim8) rung sim8 8 ;;
    sim16) rung sim16 "$full" ;;
    refuse) rung refuse "$full" "{\"refuse\": [$half]}" ;;
    silent) rung silent "$full" "{\"silent\": [$half]}" ;;
    hammer) rung hammer "$full" "" 1 ;;
    *) echo "no rung $r: real sim4 sim8 sim16 refuse silent hammer" >&2; exit 2 ;;
  esac
done

if [ "${KEEP:-0}" != 1 ]; then
  echo "== putting the Skipper's own map and program back"
  "${bench[@]}" restore --snapshot "$base/original"
fi
echo "done: $base"
if [ -n "$crossed" ]; then
  echo "PASS LINES CROSSED:$crossed" >&2
  exit 1
fi
