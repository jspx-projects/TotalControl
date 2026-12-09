#!/usr/bin/env python3
"""Answer TotalControl for every pending startup group and print the result."""

import json
import os
import socket
import time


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
        b = s.recv(65536)
        if not b:
            break
        data += b
    s.close()
    return json.loads(data)


def main():
    items = []
    answered = set()
    j = None
    for _ in range(20):
        j = rpc({"op": "get"})
        if j.get("ok"):
            break
        mismatch = j.get("mismatch") or {}
        groups = mismatch.get("groups") or []
        if not groups:
            break
        if mismatch.get("applying"):
            time.sleep(0.5)
            continue
        key = (groups[0]["id"], tuple(groups[0]["items"]))
        if key in answered:
            print("stuck on", key, flush=True)
            break
        answered.add(key)
        for group in groups:
            items.append((group["id"], list(group["items"])))
        answer = rpc({"op": "mismatch", "choice": "totalcontrol"})
        if not answer.get("ok"):
            if "being applied" in (answer.get("error") or ""):
                answered.discard(key)
                time.sleep(0.5)
                continue
            print("answer failed", json.dumps(answer), flush=True)
            break
        for _ in range(80):
            time.sleep(0.5)
            j = rpc({"op": "get"})
            mismatch = j.get("mismatch") or {}
            if j.get("ok") or (
                not mismatch.get("applying") and (mismatch.get("groups") or [])
            ):
                break
    print("items", json.dumps(items), flush=True)
    print("final", json.dumps({
        "ok": j.get("ok") if j else None,
        "error": j.get("error") if j else None,
    }), flush=True)


if __name__ == "__main__":
    main()
