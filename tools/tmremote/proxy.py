#!/usr/bin/env python3
"""Byte-exact TCP proxy for the TotalMix Remote control connection.

The Remote client talks HTTP/1.1 on TCP port 7009.  This proxy sits between
the client and the Remote server and records both directions, so the exact
request and response bytes are known: status line, headers, framing and
connection reuse.

Usage:
    tmremote proxy --listen 7109 --target 192.0.2.10:7009 --log DIR

Each connection gets a number.  Every read is written to DIR/proxy.jsonl as
one record with a timestamp, the connection, the direction and the payload.
The payload is stored as latin-1 text when it is printable, otherwise as hex.
"""
from __future__ import annotations

import argparse
import json
import os
import socket
import threading
import time


def printable(data: bytes) -> bool:
    return all(32 <= b < 127 or b in (9, 10, 13) for b in data)


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(prog="tmremote proxy")
    parser.add_argument("--listen", type=int, default=7109)
    parser.add_argument("--target", default="127.0.0.1:7009")
    parser.add_argument("--log", default="tcp-proxy")
    args = parser.parse_args(argv)

    host, port = args.target.rsplit(":", 1)
    target = (host, int(port))
    os.makedirs(args.log, exist_ok=True)
    out = open(os.path.join(args.log, "proxy.jsonl"), "w")
    lock = threading.Lock()
    counter = [0]

    def record(conn: int, direction: str, data: bytes) -> None:
        row = {
            "t": round(time.time(), 6),
            "conn": conn,
            "dir": direction,
            "bytes": len(data),
        }
        if printable(data):
            row["text"] = data.decode("latin-1")
        else:
            row["hex"] = data.hex()
        with lock:
            out.write(json.dumps(row) + "\n")
            out.flush()

    def event(conn: int, what: str) -> None:
        row = {"t": round(time.time(), 6), "conn": conn, "event": what}
        with lock:
            out.write(json.dumps(row) + "\n")
            out.flush()

    def pump(src: socket.socket, dst: socket.socket, conn: int,
             direction: str) -> None:
        try:
            while True:
                data = src.recv(65536)
                if not data:
                    break
                record(conn, direction, data)
                dst.sendall(data)
        except OSError:
            pass
        finally:
            event(conn, f"eof-{direction}")
            try:
                dst.shutdown(socket.SHUT_WR)
            except OSError:
                pass

    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", args.listen))
    listener.listen(16)
    print(f"proxy 127.0.0.1:{args.listen} -> {target[0]}:{target[1]}", flush=True)

    while True:
        client, _ = listener.accept()
        counter[0] += 1
        conn = counter[0]
        event(conn, "open")
        try:
            server = socket.create_connection(target, timeout=5)
            server.settimeout(None)
        except OSError as exc:
            print(f"conn {conn}: target failed: {exc}", flush=True)
            client.close()
            continue
        threading.Thread(target=pump, args=(client, server, conn, "c2s"),
                         daemon=True).start()
        threading.Thread(target=pump, args=(server, client, conn, "s2c"),
                         daemon=True).start()


if __name__ == "__main__":
    main()
