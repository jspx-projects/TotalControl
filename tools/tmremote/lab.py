#!/usr/bin/env python3
"""Run a TotalMix Remote session against the server, deterministically.

The earlier ad-hoc scripts produced contradictory results because they
assumed instead of checking: a stale server kept the port, a log level hid
the counters, and a client that never started looked like a client that went
offline.  This tool checks each precondition, waits for the state to change
instead of sleeping, and reports what actually happened.

Subcommands:
    lab session --state FILE --id N [--server-cmd ...]
    lab list

Every run writes DIR/summary.json and DIR/*.log.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

LAUNCHER = Path.home() / "Documents/totalmixremote/scripts/launch-totalmix-remote.sh"
SHIM = "/tmp/opencode/tm-remote-trace-net.so"
SERVER = "totalcontrol-server"


def run(cmd: list[str], **kw) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def port_pids(port: int, proto: str = "tcp") -> list[int]:
    flag = "-ltnp" if proto == "tcp" else "-lunp"
    out = run(["ss", flag]).stdout
    pids = set()
    for line in out.splitlines():
        if f":{port} " not in line:
            continue
        pids.update(int(pid) for pid in re.findall(r"pid=(\d+)", line))
    return sorted(pids)


def kill_pids(pids: list[int], what: str) -> None:
    for pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            continue
    deadline = time.time() + 5
    while time.time() < deadline and any(Path(f"/proc/{p}").exists() for p in pids):
        time.sleep(0.1)
    for pid in pids:
        if Path(f"/proc/{pid}").exists():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    if pids:
        print(f"  stopped {what}: {pids}")


def client_pids() -> list[int]:
    out = run(["pgrep", "-f", r"TotalMixRemote[.]exe$"]).stdout
    return [int(x) for x in out.split()]


def wait_for(predicate, timeout: float, what: str):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    raise SystemExit(f"timed out waiting for {what}")


def stop_everything(port: int) -> None:
    kill_pids(client_pids(), "clients")
    kill_pids(port_pids(port, "tcp") + port_pids(port, "udp"), "servers")
    wait_for(lambda: not port_pids(port, "tcp") and not port_pids(port, "udp"),
             5, f"port {port} to be free")


def start_server(binary: str, args: list[str], log: Path, port: int) -> subprocess.Popen:
    handle = open(log, "w")
    process = subprocess.Popen(
        [binary, *args], stdout=handle, stderr=subprocess.STDOUT,
        env={**os.environ, "RUST_LOG": "debug"}, start_new_session=True,
    )
    wait_for(lambda: re.search(r"serving", log.read_text(errors="ignore")) if log.exists() else None,
             10, "the server to report serving")
    wait_for(lambda: port_pids(port, "tcp"), 5, "the server to listen")
    return process


def start_client(port: int, reply_port: int, host: str, log: Path,
                 trace: Path) -> list[int]:
    env = {
        **os.environ,
        "DISPLAY": os.environ.get("DISPLAY", ":0"),
        "LD_PRELOAD": SHIM,
        "TM_TRACE_LOG": str(trace),
        "TM_BIND_REMAP": f"{port}:{reply_port}",
        "TOTALMIX_HOST_IP": host,
    }
    with open(log, "w") as handle:
        subprocess.Popen([str(LAUNCHER)], stdout=handle, stderr=subprocess.STDOUT,
                         env=env, start_new_session=True)
    wait_for(lambda: client_pids(), 15, "the client process")
    return client_pids()


def client_window() -> tuple[str, str | None]:
    """The client's window title, and a screenshot path when one was saved."""
    try:
        from Xlib import X, display
        from PIL import Image
    except Exception:
        return "", None
    try:
        screen = display.Display(os.environ.get("DISPLAY", ":0"))
    except Exception:
        return "", None
    root = screen.screen().root
    found = []

    def walk(window):
        try:
            name = window.get_wm_name()
        except Exception:
            name = None
        if name and str(name).startswith("RME TotalMix Remote"):
            found.append((str(name), window))
        for child in window.query_tree().children:
            walk(child)

    walk(root)
    if not found:
        return "", None
    title, window = found[0]
    path = None
    try:
        geometry = window.get_geometry()
        image = window.get_image(0, 0, geometry.width, geometry.height,
                                 X.ZPixmap, 0xFFFFFFFF)
        path = "/tmp/opencode/lab/window.png"
        os.makedirs(os.path.dirname(path), exist_ok=True)
        Image.frombytes("RGB", (geometry.width, geometry.height),
                        image.data, "raw", "BGRX").save(path)
    except Exception:
        path = None
    return title, path


def count(log: Path, pattern: str) -> int:
    try:
        return len(re.findall(pattern, log.read_text(errors="ignore")))
    except OSError:
        return 0


def session(args) -> int:
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    server_log = out / "server.log"
    client_log = out / "client.log"
    trace = out / "trace.log"

    stop_everything(args.port)
    source = (["--core", args.core] if args.core
              else ["--state", args.state])
    if args.extra:
        source += ["--extra", args.extra]
    server = start_server(args.binary, [
        *source, "--device", args.device, "--id", str(args.id),
        "--http", f"0.0.0.0:{args.port}", "--udp", f"0.0.0.0:{args.port}",
        "--reply-port", str(args.reply_port),
    ], server_log, args.port)
    print(f"server up: {server.pid}")

    try:
        pids = start_client(args.port, args.reply_port, args.host, client_log, trace)
        print(f"client up: {pids}")

        # The client must fetch the state before a session means anything.
        wait_for(lambda: count(server_log, r"GET totalmix"), 20, "the state fetch")
        # A live session shows meter replies; the timeout is the verdict.
        deadline = time.time() + args.seconds
        best = 0
        while time.time() < deadline:
            best = max(best, count(server_log, r"meters "))
            time.sleep(0.25)
        meters = count(server_log, r"meters ")
        acks = count(server_log, r"ack ")
        title, shot = client_window()
        retries = count(trace, r"hex=055a") if trace.exists() else 0
        offline = "(offline)" in title.lower() or not title
        # The title is the client's own verdict; handshake count is informational.
        state = "ONLINE" if (meters > 0 and not offline) else "OFFLINE"
        summary = {
            "state_file": args.state,
            "device": args.device,
            "id": args.id,
            "meters": meters,
            "acks": acks,
            "state_fetches": count(server_log, r"GET totalmix"),
            "handshake_sends": retries,
            "title": title,
            "screenshot": shot,
            "session": state,
        }
        (out / "summary.json").write_text(json.dumps(summary, indent=1))
        print(json.dumps(summary, indent=1))
        return 0 if state == "ONLINE" else 1
    finally:
        stop_everything(args.port)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="lab")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("session")
    p.add_argument("--state", default="")
    p.add_argument("--core", default="", help="open a device instead of a blob")
    p.add_argument("--extra", default="", help="profile blob with extra records")
    p.add_argument("--id", type=int, default=1)
    p.add_argument("--device", default="Fireface UCX (1)")
    p.add_argument("--port", type=int, default=7010)
    p.add_argument("--reply-port", type=int, default=17010)
    p.add_argument("--host", default="192.168.1.164")
    p.add_argument("--seconds", type=float, default=6)
    p.add_argument("--out", default="/tmp/opencode/lab")
    p.add_argument("--binary", default=None)
    p.set_defaults(func=session)

    args = parser.parse_args(argv)
    if getattr(args, "binary", None) is None:
        args.binary = str(Path(__file__).resolve().parents[2]
                         / "ui/totalcontrol/target/debug" / SERVER)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
