#!/usr/bin/env python3
"""Answer the startup mismatch groups and report the final state.

Usage:
  answer.py [--expect-clean] [choice[,choice...]]

Choices are consumed in order, one per pending group. When the list is
exhausted the last choice repeats. The default choice is "totalcontrol".
Valid choices are the server answers: totalcontrol, device, always.

With --expect-clean no group is answered. A pending group is a failure.

Exit status is 0 only when the final get reports ok, no pending mismatch
and no sync_error. Any timeout, stuck group or failed answer exits 1.
Retries are driven by the structured mismatch state, never by parsing
human-readable error text.
"""

import json
import os
import socket
import sys
import time

DEADLINE_SECS = int(os.environ.get("ANSWER_TIMEOUT_SECS", "120"))
POLL_SECS = 0.25


def socket_path():
    runtime = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    return os.path.join(runtime, "totalcontrol", "settings.sock")


def rpc(obj):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(5)
    s.connect(socket_path())
    s.sendall((json.dumps(obj) + "\n").encode())
    data = b""
    while not data.endswith(b"\n"):
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    return json.loads(data)


def poll_get(deadline):
    """Return the first get response before the deadline, else None."""
    while time.monotonic() < deadline:
        try:
            return rpc({"op": "get"})
        except (OSError, ValueError):
            time.sleep(POLL_SECS)
    return None


def clean(j):
    return bool(j) and bool(j.get("ok")) and not j.get("mismatch") \
        and not j.get("sync_error")


def main(argv):
    expect_clean = "--expect-clean" in argv
    choices = [arg for arg in argv if arg != "--expect-clean"]
    choice_list = []
    for arg in choices:
        choice_list.extend(part for part in arg.split(",") if part)
    if not choice_list:
        choice_list = ["totalcontrol"]
    for choice in choice_list:
        if choice not in ("totalcontrol", "device", "always"):
            print(f"invalid choice {choice!r}", flush=True)
            return 1

    deadline = time.monotonic() + DEADLINE_SECS
    items = []
    answered = set()
    failures = 0

    while time.monotonic() < deadline:
        j = poll_get(min(deadline, time.monotonic() + 10))
        if j is None:
            continue
        if clean(j):
            print("items", json.dumps(items), flush=True)
            print("final", json.dumps({"ok": True}), flush=True)
            return 0
        if j.get("ok"):
            # ok with a sync_error: a post-write difference is a failure.
            print("items", json.dumps(items), flush=True)
            print("final", json.dumps({
                "ok": False,
                "sync_error": j.get("sync_error"),
            }), flush=True)
            return 1
        mismatch = j.get("mismatch") or {}
        groups = mismatch.get("groups") or []
        if not groups:
            time.sleep(POLL_SECS)
            continue
        if expect_clean:
            print("items", json.dumps(items), flush=True)
            print("final", json.dumps({
                "ok": False,
                "error": "mismatch pending on an expected-clean start",
                "groups": groups,
            }), flush=True)
            return 1
        if mismatch.get("applying"):
            time.sleep(POLL_SECS)
            continue
        group = groups[0]
        group_id = group.get("id")
        if group_id in answered:
            failures += 1
            print(f"stuck on group {group_id!r}", flush=True)
            break
        choice = choice_list[min(len(answered), len(choice_list) - 1)]
        answer = rpc({"op": "mismatch", "choice": choice})
        if answer.get("ok"):
            answered.add(group_id)
            items.append({
                "group": group_id,
                "choice": choice,
                "items": list(group.get("items") or []),
            })
            continue
        # The answer was refused. Re-poll the structured state: while the
        # chosen state is applying, groups[0] stays but applying is true.
        failures += 1
        if failures > 3:
            print("answer failed", json.dumps(answer), flush=True)
            break
        time.sleep(POLL_SECS)

    print("items", json.dumps(items), flush=True)
    print("final", json.dumps({
        "ok": False,
        "error": "timed out waiting for a clean final state",
    }), flush=True)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
