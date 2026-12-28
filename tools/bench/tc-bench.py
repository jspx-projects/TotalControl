#!/usr/bin/env python3
"""Single bench tool for the TotalControl protocols.

Subcommands:

  link      Native TCS link socket (TCL0): snapshot dump, filtered delta
            listen, reversible one-record writes. A ping thread sends
            KIND_PING every second; the server expires clients silent
            for 5 s (totalcontrol/src/link.rs).

  remote    TotalMix Remote protocol (UDP 7010 + HTTP state fetch):
            fetch/get/set single or multi-record frames, and burst --
            one oversized set frame toggling many cell records, then a
            restore of every touched record from the fetched snapshot.
            Used to drive a live session past the server change-log ring
            (H14 resync verification).

Record keys are 4 bytes. A cell record is [field, dest, src, kind] with
kind & 0x40 set (field 0 = level, 1 = pan, 2 = flags). Anything else is a
channel record [prop_lo, prop_hi, elem_lo, elem_hi], printed as hex.

Examples:
    tc-bench.py link --seconds 60
    tc-bench.py link --seconds 600 --src 8 --dest 9
    tc-bench.py link --snapshot-only
    tc-bench.py link --set 000908c0=-20.0 --set 000908c0=-23.491
    tc-bench.py remote get 000908c0
    tc-bench.py remote set 000908c0=-20.0
    tc-bench.py remote snapshot --out state.jsonl
    tc-bench.py remote burst --exclude-src 3 --settle 10

Remote notes (learned the hard way):
  * The server replies to <client IPv4>:7010, not to the UDP source port.
    Bind that exact address (default 127.0.0.3:7010).
  * Read the HTTP body by Content-length and return at once. The server
    keeps the connection open, and the UDP entry allocated by ?t=all
    expires after 2 s; waiting for EOF loses the session.
  * A set frame is acked before it is applied. Wait for the ack, then
    allow apply time before reading values back.
"""
import argparse
import json
import os
import socket
import struct
import sys
import threading
import time

# ---------------------------------------------------------------- link

MAGIC = b"TCL0"
KIND_HELLO = 1
KIND_HELLO_ACK = 2
KIND_SNAPSHOT = 3
KIND_DELTA = 4
KIND_SET_BATCH = 6
KIND_PING = 12


def link_send(s, kind, payload, seq=0):
    s.sendall(MAGIC + struct.pack("<HHIII", kind, 0, len(payload), seq, 0) + payload)


def link_recv_exact(s, n):
    buf = b""
    while len(buf) < n:
        chunk = s.recv(n - len(buf))
        if not chunk:
            raise EOFError("closed")
        buf += chunk
    return buf


def link_read_frame(s):
    hdr = link_recv_exact(s, 20)
    if hdr[:4] != MAGIC:
        raise ValueError(f"bad magic {hdr[:4]!r}")
    kind, flags, ln, seq, _res = struct.unpack("<HHIII", hdr[4:20])
    return kind, flags, link_recv_exact(s, ln) if ln else b""


def decode_rec(key, val):
    if key[3] & 0x40:
        return (f"CELL field={key[0]} dest={key[1]} src={key[2]} "
                f"kind=0x{key[3]:02x} val={val:.3f}")
    prop = key[0] | (key[1] << 8)
    elem = key[2] | (key[3] << 8)
    return f"CHAN prop=0x{prop:04x} elem=0x{elem:04x} key={key.hex()} val={val:.4g}"


def parse_records(body, offset=0):
    out = []
    for off in range(offset, len(body) - 7, 8):
        key = body[off:off + 4]
        val = struct.unpack("<f", body[off + 4:off + 8])[0]
        out.append((key, val))
    return out


def link_wanted(key, args):
    if key[3] & 0x40:
        if args.src is not None and key[2] not in args.src:
            return False
        if args.dest is not None and key[1] not in args.dest:
            return False
        if args.field is not None and key[0] not in args.field:
            return False
        return True
    # Channel records carry no src/dest/field; a cell filter excludes them.
    if args.src is not None or args.dest is not None or args.field is not None:
        return False
    return args.show_chan


def link_connect(path, meter_hz):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(10)
    s.connect(path)
    hello = {
        "version_major": 1, "version_minor": 0,
        "client_name": "tc-bench", "client_version": "0",
        "instance_id": f"tc-bench-{os.getpid()}",
        "epoch": 0, "revision": 0, "meter_hz": meter_hz,
        "dialog_capable": True,
    }
    link_send(s, KIND_HELLO, json.dumps(hello).encode())
    return s


def ping_loop(s, stop):
    while not stop.wait(1.0):
        try:
            link_send(s, KIND_PING, b"")
        except OSError:
            return


def cmd_link(args):
    args.show_chan = not args.no_chan
    for name in ("src", "dest", "field"):
        v = getattr(args, name)
        if v is not None:
            setattr(args, name, set(v))
    path = args.socket or os.path.join(
        os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"),
        "totalcontrol", "link.sock")

    if args.set:
        s = link_connect(path, args.meter_hz)
        stop = threading.Event()
        threading.Thread(target=ping_loop, args=(s, stop), daemon=True).start()
        try:
            while True:
                kind, flags, pl = link_read_frame(s)
                if kind == KIND_HELLO_ACK:
                    print("ack", pl[:120].decode(errors="replace"), flush=True)
                elif kind == KIND_SNAPSHOT and not (flags & 1):
                    break
            for i, item in enumerate(args.set):
                keyhex, _, val = item.partition("=")
                key = bytes.fromhex(keyhex)
                if len(key) != 4:
                    args._ap.error(f"bad key {keyhex!r}")
                link_send(s, KIND_SET_BATCH,
                          struct.pack("<QQB", 9000 + i, 0, 0) + key + struct.pack("<f", float(val)))
                print(f"set {keyhex} = {val}", flush=True)
                time.sleep(1.0)
            time.sleep(0.5)
        finally:
            stop.set()
            s.close()
        return 0

    s = link_connect(path, args.meter_hz)
    stop = threading.Event()
    threading.Thread(target=ping_loop, args=(s, stop), daemon=True).start()
    snap = []
    try:
        while True:
            kind, flags, pl = link_read_frame(s)
            if kind == KIND_SNAPSHOT:
                snap.extend(parse_records(pl, 16))
                if not (flags & 1):
                    break
            elif kind == KIND_HELLO_ACK:
                ack = json.loads(pl)
                print(f"HELLO_ACK epoch={ack.get('epoch')} revision={ack.get('revision')}", flush=True)
        print(f"SNAPSHOT records={len(snap)}", flush=True)
        if args.snapshot_out:
            with open(args.snapshot_out, "w") as fh:
                for key, val in snap:
                    fh.write(json.dumps({"key": key.hex(), "value": val}) + "\n")
        if args.snapshot_only:
            for key, val in snap:
                if link_wanted(key, args):
                    print("  " + decode_rec(key, val), flush=True)
            return 0
        deadline = time.time() + args.seconds if args.seconds > 0 else None
        print("LISTENING", flush=True)
        while deadline is None or time.time() < deadline:
            try:
                kind, flags, pl = link_read_frame(s)
            except socket.timeout:
                continue
            if kind == KIND_DELTA and len(pl) >= 28:
                _epoch, base, rev, origin = struct.unpack("<QQQI", pl[:28])
                lines = [decode_rec(k, v) for k, v in parse_records(pl, 28) if link_wanted(k, args)]
                if lines:
                    print(f"DELTA rev={rev} base={base} origin={origin} t={time.time():.2f}", flush=True)
                    for ln in lines:
                        print("  " + ln, flush=True)
    except (EOFError, ValueError, json.JSONDecodeError) as e:
        print(f"ERR {e}", flush=True)
        return 1
    finally:
        stop.set()
        s.close()
    print("DONE", flush=True)
    return 0


# -------------------------------------------------------------- remote

R_HEARTBEAT, R_SET, R_ACK, R_DELTA, R_DELTA_ACK, R_CLOSE = 0x01, 0x05, 0x09, 0x0B, 0x0E, 0x11
R_SESSION_ID_KEY = bytes([0x00, 0x00, 0x00, 0xD0])
R_SEQUENCE_KEY = bytes([0x09, 0x00, 0x00, 0xD0])
R_SESSION_KEY = bytes([0x1E, 0x00, 0x00, 0xB0])


def log(*a):
    print(f"{time.strftime('%H:%M:%S')}", *a, flush=True)


def r_frame(cmd, magic, seq, body):
    return struct.pack("<B3sHH", cmd, magic, seq, 8 + len(body)) + body


class RemoteClient:
    """One registered Remote UDP session plus its HTTP state fetch."""

    def __init__(self, host_ip, port, local_ip, host_port):
        self.server = (host_ip, port)
        self.local_ip = local_ip
        self.host_port = host_port
        self.udp = None
        self.magic = None
        self.seq = 0
        self.stop = threading.Event()
        self.stats = {"ack": 0, "delta": 0, "close": 0, "delta_bytes": []}
        self.state = {}       # key bytes -> value bytes (from fetch)
        self.order = []

    def http_get(self, path):
        s = socket.socket()
        s.bind((self.local_ip, 0))
        s.connect(self.server)
        s.settimeout(10)
        s.sendall(f"GET {path} HTTP/1.1\r\nHost: {self.server[0]}:{self.server[1]}\r\n"
                  f"Connection: close\r\n\r\n".encode())
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = s.recv(65536)
            if not chunk:
                break
            data += chunk
        head, _, body = data.partition(b"\r\n\r\n")
        want = 0
        for line in head.decode("latin1").splitlines():
            if line.lower().startswith("content-length:"):
                want = int(line.split(":", 1)[1].strip())
        while len(body) < want:
            chunk = s.recv(65536)
            if not chunk:
                break
            body += chunk
        s.close()
        return body[:want]

    def device_name(self):
        # ?t=deviceList is ["Fireface UCX (1)", <id>] on TMFX 2.x (names
        # first, one id last); older servers return [["name", id], ...].
        devs = json.loads(self.http_get("/?t=deviceList"))
        first = devs[0]
        name = first[0] if isinstance(first, (list, tuple)) else first
        return str(name).replace(" ", "-")

    def fetch_body(self):
        # A full state-session pool returns an empty body; retry until a
        # slot frees (sessions expire after ~15 s server-side).
        name = self.device_name()
        for _ in range(60):
            body = self.http_get(f"/totalmix/{name}?t=all")
            if body:
                return name, body
            time.sleep(0.5)
        raise RuntimeError("empty ?t=all body after 30 s (state pool full?)")

    def fetch_state(self):
        name, body = self.fetch_body()
        self.state = {}
        self.order = []
        for i in range(0, len(body) - 7, 8):
            k = body[i:i + 4]
            self.state[k] = body[i + 4:i + 8]
            self.order.append(k)
        sid = int(struct.unpack("<f", self.state[R_SESSION_ID_KEY])[0]) & 0xFFFF
        self.magic = bytes([0x5A, sid & 0xFF, sid >> 8])
        seqv = int(struct.unpack("<f", self.state.get(R_SEQUENCE_KEY, b"\0\0\0\0"))[0]) & 0xFFF
        log(f"device {name} records={len(self.state)} magic={self.magic.hex()} seq={seqv}")
        return seqv

    def _recv_loop(self):
        while not self.stop.is_set():
            try:
                data, _ = self.udp.recvfrom(65535)
            except socket.timeout:
                continue
            except OSError:
                continue  # ICMP errors must not kill the receive loop
            if len(data) < 8 or data[1:4] != self.magic:
                continue
            cmd = data[0]
            seq = struct.unpack("<H", data[4:6])[0]
            if cmd == R_ACK:
                self.stats["ack"] += 1
                log("ack seq", seq)
            elif cmd == R_DELTA:
                self.stats["delta"] += 1
                self.stats["delta_bytes"].append(len(data))
                try:
                    self.udp.sendto(r_frame(R_DELTA_ACK, self.magic, seq, b""), self.server)
                except OSError:
                    pass
            elif cmd == R_CLOSE:
                self.stats["close"] += 1
                log("SESSION CLOSE seq", seq)

    def _beat_loop(self):
        while not self.stop.is_set():
            try:
                self.udp.sendto(r_frame(R_HEARTBEAT, self.magic, 0, b""), self.server)
            except OSError:
                pass
            self.stop.wait(0.2)

    def connect(self):
        seqv = self.fetch_state()
        self.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp.bind((self.local_ip, self.host_port))
        self.udp.settimeout(0.5)
        threading.Thread(target=self._recv_loop, daemon=True).start()
        threading.Thread(target=self._beat_loop, daemon=True).start()
        self.seq = seqv
        self.send_set([(R_SESSION_KEY, struct.pack("<f", 0.0))], wait_ack=True, timeout=10)
        if self.stats["ack"] == 0:
            raise RuntimeError("no registration ack in 10 s (session entry missing?)")

    def send_set(self, items, wait_ack=True, timeout=180):
        """items: list of (key_bytes, value_bytes). One frame. Returns acked."""
        self.seq = (self.seq + 1) & 0xFFF
        body = b"".join(k + v for k, v in items)
        before = self.stats["ack"]
        self.udp.sendto(r_frame(R_SET, self.magic, self.seq, body), self.server)
        if not wait_ack:
            return None
        t0 = time.time()
        while self.stats["ack"] <= before and time.time() - t0 < timeout:
            time.sleep(0.2)
        ok = self.stats["ack"] > before
        log(f"set seq={self.seq} records={len(items)} acked={ok} after {time.time()-t0:.1f}s")
        return ok

    def get(self, keyhex):
        k = bytes.fromhex(keyhex)
        if k not in self.state:
            return None
        return struct.unpack("<f", self.state[k])[0]

    def close(self):
        self.stop.set()


def cmd_remote(args):
    c = RemoteClient(args.host, args.port, args.local_ip, args.host_port)
    if args.remote_cmd == "get":
        _name, body = c.fetch_body()
        state = {}
        for i in range(0, len(body) - 7, 8):
            state[body[i:i + 4]] = struct.unpack("<f", body[i + 4:i + 8])[0]
        for keyhex in args.keys:
            k = bytes.fromhex(keyhex)
            print(f"[{', '.join(str(b) for b in k)}] = {state.get(k)}")
        return 0

    if args.remote_cmd == "snapshot":
        c.fetch_state()
        if args.out:
            with open(args.out, "w") as fh:
                for k in c.order:
                    fh.write(json.dumps({"key": k.hex(),
                                         "value": struct.unpack("<f", c.state[k])[0]}) + "\n")
            print(f"wrote {len(c.order)} records to {args.out}")
        else:
            for k in c.order:
                print("  " + decode_rec(k, struct.unpack("<f", c.state[k])[0]), flush=True)
        return 0

    c.connect()
    try:
        if args.remote_cmd == "set":
            items = []
            for item in args.items:
                keyhex, _, val = item.partition("=")
                items.append((bytes.fromhex(keyhex), struct.pack("<f", float(val))))
            c.send_set(items)
            time.sleep(args.settle)
            return 0

        if args.remote_cmd == "burst":
            excl_src = set(args.exclude_src or [])
            excl_dest = set(args.exclude_dest or [0])
            writes = {}
            orig = {}
            for k in c.order:
                field, dest, src, kind = k[0], k[1], k[2], k[3]
                if kind < 0x40 or field not in (0, 1) or dest in excl_dest or src in excl_src:
                    continue
                cur = struct.unpack("<f", c.state[k])[0]
                orig[k] = c.state[k]
                if field == 0:
                    new = -300.0 if cur > -65.0 else -20.0
                else:
                    new = 0.37 if cur == 0.0 else -cur
                writes[k] = struct.pack("<f", new)
            log(f"burst records={len(writes)} excl_src={sorted(excl_src)} excl_dest={sorted(excl_dest)}")
            try:
                c.send_set(list(writes.items()))
                log(f"settling {args.settle}s (watch the peer session here)")
                time.sleep(args.settle)
            finally:
                restore = [(k, orig[k]) for k in writes]
                half = len(restore) // 2
                log(f"restoring {len(restore)} records")
                if half:
                    c.send_set(restore[:half])
                c.send_set(restore[half:])
                time.sleep(2)
            log("burst done stats", c.stats)
            return 0
    finally:
        c.close()
    return 0


# ----------------------------------------------------------------- main

def main():
    ap = argparse.ArgumentParser(description="TotalControl protocol bench tool (link + remote).")
    sub = ap.add_subparsers(dest="cmd", required=True)

    lp = sub.add_parser("link", help="native TCS link socket")
    lp.add_argument("--socket", default=None)
    lp.add_argument("--seconds", type=float, default=0)
    lp.add_argument("--src", type=int, action="append")
    lp.add_argument("--dest", type=int, action="append")
    lp.add_argument("--field", type=int, action="append")
    lp.add_argument("--no-chan", action="store_true")
    lp.add_argument("--snapshot-only", action="store_true")
    lp.add_argument("--snapshot-out", default=None)
    lp.add_argument("--set", action="append", default=[], metavar="KEY=VALUE")
    lp.add_argument("--meter-hz", type=int, default=5)
    lp.set_defaults(func=cmd_link, _ap=lp)

    rp = sub.add_parser("remote", help="TotalMix Remote protocol")
    rp.add_argument("--host", default="127.0.0.2")
    rp.add_argument("--port", type=int, default=7010)
    rp.add_argument("--local-ip", default="127.0.0.3")
    rp.add_argument("--host-port", type=int, default=7010)
    rsub = rp.add_subparsers(dest="remote_cmd", required=True)
    g = rsub.add_parser("get"); g.add_argument("keys", nargs="+")
    s = rsub.add_parser("set"); s.add_argument("items", nargs="+", metavar="KEY=VALUE")
    s.add_argument("--settle", type=float, default=2.0)
    sn = rsub.add_parser("snapshot"); sn.add_argument("--out", default=None)
    b = rsub.add_parser("burst")
    b.add_argument("--exclude-src", type=int, action="append", default=[])
    b.add_argument("--exclude-dest", type=int, action="append", default=None)
    b.add_argument("--settle", type=float, default=10.0)
    rp.set_defaults(func=cmd_remote)

    args = ap.parse_args()
    try:
        return args.func(args)
    except BrokenPipeError:
        return 0


if __name__ == "__main__":
    sys.exit(main())
