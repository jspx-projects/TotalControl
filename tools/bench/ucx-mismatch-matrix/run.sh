#!/bin/bash
# Run the UCX startup mismatch matrix. The unit is written deliberately.
# Usage: run.sh <state.tcstate> [card] [name-filter]
set -u
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
TOOL=${UCX_STATE_PREPARE:-$ROOT/tools/bench/ucx-state-prepare/target/release/ucx-state-prepare}
UI=$ROOT/ui/totalcontrol
SPECS=$ROOT/tools/bench/ucx-mismatch-matrix/specs
STATE=${1:?usage: run.sh <state.tcstate> [card] [name-filter]}
CARD=${2:-2}
FILTER=${3:-}
WORKDIR=$(mktemp -d "${TMPDIR:-/tmp}/ucx-mismatch-matrix.XXXXXX")
mkdir -p "$WORKDIR/backups"
echo "state $STATE"
echo "workdir $WORKDIR"

stop() {
  pkill -TERM -x totaldaemon 2>/dev/null || true
  pkill -TERM -x totalcontrol-se 2>/dev/null || true
  sleep 3
}

for spec in "$SPECS"/*.json; do
  name=$(basename "$spec" .json)
  if [ -n "$FILTER" ] && [[ "$name" != *"$FILTER"* ]]; then
    continue
  fi
  echo "=== $name"
  stop
  "$TOOL" prepare_spec "$STATE" "$WORKDIR/backups/$name.scene.json" "$spec" "$CARD" \
    >"$WORKDIR/$name.prepare.log" 2>&1 || {
      echo "prepare failed"
      tail -8 "$WORKDIR/$name.prepare.log"
      continue
    }
  sleep 5
  (cd "$UI" && setsid nohup ./target/release/totaldaemon >"$WORKDIR/$name.daemon.log" 2>&1 < /dev/null &)
  sleep 8
  python3 "$ROOT/tools/bench/ucx-mismatch-matrix/answer.py"
  stop
done

(cd "$UI" && setsid nohup ./target/release/totaldaemon >"$WORKDIR/final.daemon.log" 2>&1 < /dev/null &)
sleep 8
echo "=== final"
python3 - <<'PY'
import json, os, socket
p = os.path.join(os.environ.get('XDG_RUNTIME_DIR', f'/run/user/{os.getuid()}'),
                 'totalcontrol', 'settings.sock')
s = socket.socket(socket.AF_UNIX)
s.connect(p)
s.sendall(b'{"op":"get"}\n')
d = b''
while not d.endswith(b'\n'):
    b = s.recv(65536)
    if not b:
        break
    d += b
j = json.loads(d)
print(json.dumps({
    'ok': j.get('ok'),
    'error': j.get('error'),
    'groups': (j.get('mismatch') or {}).get('groups', []),
}, indent=1))
PY
