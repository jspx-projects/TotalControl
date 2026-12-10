#!/bin/bash
# Run the UCX startup mismatch matrix. The unit is written deliberately.
# Usage: run.sh <state.tcstate> [card] [name-filter]
#
# Environment:
#   SPECS_DIR          spec directory (default: ./specs next to this script)
#   ANSWER_CHOICES     comma-separated answers consumed per group
#                      (default: totalcontrol)
#   SKIP_BUILD=1       do not rebuild the prepare tool and TCS release binaries
#   UCX_MATRIX_WORKDIR evidence directory (default: a timestamped directory
#                      under docs/work/bench/data/)
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
UI=$ROOT/ui/totalcontrol
TOOL=${UCX_STATE_PREPARE:-$ROOT/tools/bench/ucx-state-prepare/target/release/ucx-state-prepare}
SPECS=${SPECS_DIR:-$ROOT/tools/bench/ucx-mismatch-matrix/specs}
STATE=${1:?usage: run.sh <state.tcstate> [card] [name-filter]}
CARD=${2:-2}
FILTER=${3:-}
CHOICES=${ANSWER_CHOICES:-totalcontrol}
STAMP=$(date +%Y%m%d-%H%M%S)
WORKDIR=${UCX_MATRIX_WORKDIR:-$ROOT/docs/work/bench/data/ucx-mismatch-matrix-$STAMP}
mkdir -p "$WORKDIR/backups"
echo "state $STATE"
echo "workdir $WORKDIR"
echo "WARNING: this stops TCS, writes the unit deliberately, and restarts TCS on the restored state."

if [ "${SKIP_BUILD:-0}" != 1 ]; then
  echo "building prepare tool and TCS release binaries"
  cargo build --release --quiet --manifest-path "$ROOT/tools/bench/ucx-state-prepare/Cargo.toml" || exit 1
  (cd "$UI" && cargo build --release --quiet -p totaldaemon -p totalcontrol-server) || exit 1
fi

# Back up the state document. A Device answer legitimately saves the
# adopted state over it; the trap puts the user's document back.
cp "$STATE" "$WORKDIR/state.tcstate.backup" || exit 1

# Back up TCS settings too. An Always answer stores a per-unit policy
# there, which would silently answer later trials without a card.
SETTINGS_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/totalcontrol/tcs-settings.json"
SETTINGS_EXISTED=0
if [ -f "$SETTINGS_FILE" ]; then
  cp "$SETTINGS_FILE" "$WORKDIR/tcs-settings.backup" || exit 1
  SETTINGS_EXISTED=1
fi

# Preflight: every spec must be a bare JSON array before anything stops
# or writes. The prepare tool repeats this validation before opening
# the unit; this check keeps a bad round from starting at all.
python3 - "$SPECS" <<'PY' || exit 1
import glob, json, os, sys
specs = sorted(glob.glob(os.path.join(sys.argv[1], "*.json")))
if not specs:
    print("no specs found", file=sys.stderr)
    sys.exit(1)
for path in specs:
    with open(path) as fh:
        data = json.load(fh)
    if not isinstance(data, list):
        print(f"{path}: spec must be a bare array", file=sys.stderr)
        sys.exit(1)
print(f"preflight: {len(specs)} spec(s) parse as arrays")
PY

stop_daemon() {
  pkill -TERM -x totaldaemon 2>/dev/null || true
  pkill -TERM -x totalcontrol-se 2>/dev/null || true
  local waited=0
  while pgrep -x totaldaemon >/dev/null 2>&1 || pgrep -x totalcontrol-se >/dev/null 2>&1; do
    if [ "$waited" -ge 10 ]; then
      pkill -KILL -x totaldaemon 2>/dev/null || true
      pkill -KILL -x totalcontrol-se 2>/dev/null || true
    fi
    sleep 0.25
    waited=$((waited + 1))
    if [ "$waited" -ge 40 ]; then
      echo "daemon did not stop" >&2
      return 1
    fi
  done
}

start_daemon() {
  local log=$1
  # --fork detaches the daemon from this script's process tree so bash
  # does not wait for it at exit.
  (cd "$UI" && setsid --fork nohup ./target/release/totaldaemon >"$log" 2>&1 < /dev/null &)
  disown -a 2>/dev/null || true
  # Readiness barrier: the settings socket answers a get.
  python3 - <<'PY'
import json, os, socket, sys, time
path = os.path.join(os.environ.get('XDG_RUNTIME_DIR', f'/run/user/{os.getuid()}'),
                    'totalcontrol', 'settings.sock')
deadline = time.time() + 60
while time.time() < deadline:
    try:
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(2)
        s.connect(path)
        s.sendall(b'{"op":"get"}\n')
        data = b''
        while not data.endswith(b'\n'):
            chunk = s.recv(65536)
            if not chunk:
                break
            data += chunk
        s.close()
        json.loads(data)
        sys.exit(0)
    except (OSError, ValueError):
        time.sleep(0.25)
print("settings socket did not answer within 60 s", file=sys.stderr)
sys.exit(1)
PY
}

CLEANED=0
cleanup() {
  local rc=$?
  if [ "$CLEANED" = 1 ]; then
    exit "$rc"
  fi
  CLEANED=1
  trap - EXIT INT TERM
  echo "=== cleanup: restore user state and restart TCS"
  stop_daemon || true
  # Put the user's document and settings back first: a Device answer
  # legally saved the adopted state over $STATE during the trial, and
  # restore_state must load the user's document, not the adopted one.
  cp "$WORKDIR/state.tcstate.backup" "$STATE" || true
  if [ "$SETTINGS_EXISTED" = 1 ]; then
    cp "$WORKDIR/tcs-settings.backup" "$SETTINGS_FILE" || true
  else
    rm -f "$SETTINGS_FILE"
  fi
  "$TOOL" restore_state "$STATE" "$CARD" >"$WORKDIR/restore.log" 2>&1 \
    || echo "WARNING: restore_state failed; see $WORKDIR/restore.log"
  start_daemon "$WORKDIR/final.daemon.log" || rc=1
  if ! python3 "$ROOT/tools/bench/ucx-mismatch-matrix/answer.py" --expect-clean \
      >"$WORKDIR/final-check.log" 2>&1; then
    echo "WARNING: final start is not clean; see $WORKDIR/final-check.log"
    rc=1
  fi
  exit "$rc"
}
trap cleanup EXIT INT TERM

FAILURES=0
TRIALS=0
for spec in "$SPECS"/*.json; do
  [ -e "$spec" ] || continue
  name=$(basename "$spec" .json)
  if [ -n "$FILTER" ] && [[ "$name" != *"$FILTER"* ]]; then
    continue
  fi
  TRIALS=$((TRIALS + 1))
  echo "=== $name"
  stop_daemon || { echo "FAIL $name: daemon did not stop"; exit 1; }
  # Deterministic baseline for every trial: the previous trial's answer
  # may have saved a different document over $STATE.
  cp "$WORKDIR/state.tcstate.backup" "$STATE" || exit 1
  if ! "$TOOL" prepare_spec "$STATE" "$WORKDIR/backups/$name.scene.json" "$spec" "$CARD" \
      >"$WORKDIR/$name.prepare.log" 2>&1; then
    echo "FAIL $name: prepare failed"
    tail -8 "$WORKDIR/$name.prepare.log"
    exit 1
  fi
  start_daemon "$WORKDIR/$name.daemon.log" || { echo "FAIL $name: daemon did not start"; exit 1; }
  if ! python3 "$ROOT/tools/bench/ucx-mismatch-matrix/answer.py" "$CHOICES" \
      >"$WORKDIR/$name.answer.log" 2>&1; then
    echo "FAIL $name: answer/final check failed"
    cat "$WORKDIR/$name.answer.log"
    exit 1
  fi
  cat "$WORKDIR/$name.answer.log"
  # Second start must be clean: no dialog, no sync_error.
  stop_daemon || { echo "FAIL $name: daemon did not stop for second start"; exit 1; }
  start_daemon "$WORKDIR/$name.second-daemon.log" || { echo "FAIL $name: second start failed"; exit 1; }
  if ! python3 "$ROOT/tools/bench/ucx-mismatch-matrix/answer.py" --expect-clean \
      >"$WORKDIR/$name.second.log" 2>&1; then
    echo "FAIL $name: second start is not clean"
    cat "$WORKDIR/$name.second.log"
    exit 1
  fi
  echo "ok $name"
done

if [ "$TRIALS" = 0 ]; then
  echo "no trials matched filter '$FILTER' in $SPECS"
  exit 1
fi
echo "all $TRIALS trial(s) passed; evidence in $WORKDIR"
