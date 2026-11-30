"""Command line entry point for the TotalMix Remote/OSC tools."""
from __future__ import annotations

import argparse
import sys

from . import correlate, mock, osc, proxy, remote, state, sweep


def parse_bind(value: str):
    host, _, port = value.rpartition(":")
    return (host or "0.0.0.0", int(port))


def cmd_osc(args):
    client = osc.Client(args.host, port=args.port, bind=parse_bind(args.bind))
    try:
        if args.action == "send":
            client.send(args.address, *[float(v) for v in args.values])
            print("sent")
        elif args.action == "listen":
            for address, values in client.collect(args.seconds).items():
                print(address, values)
        elif args.action == "select":
            print(client.select(args.bus, args.bank, args.offset))
    finally:
        client.close()


def cmd_state(args):
    if args.action == "show":
        for key, raw in state.read(args.file).items():
            try:
                value = f"{state.as_float(raw):.3f}"
            except Exception:
                value = raw.hex()
            print(f"{key.hex()} {state.describe(key):28s} {value}")
    elif args.action == "diff":
        rows = state.diff(state.read(args.before), state.read(args.after))
        state.format_diff(rows)
        print(f"{len(rows)} records differ")


def cmd_remote(args):
    if args.action == "devices":
        print(remote.fetch_device_list(args.host, args.port))
    elif args.action == "state":
        data = remote.fetch_state(args.host, args.device, args.port)
        with open(args.out, "wb") as handle:
            handle.write(data)
        print(f"{len(data)} bytes, {len(state.parse(data))} records")
    elif args.action == "udp":
        deltas = acks = meters = 0
        for _, _, _, _, _, frame in remote.read_trace(args.trace):
            if not frame:
                continue
            if frame[0] == remote.CMD_DELTA:
                deltas += 1
            elif frame[0] == remote.CMD_ACK:
                acks += 1
            elif frame[0] == remote.CMD_METER:
                meters += 1
        print(f"state deltas {deltas}, acks {acks}, meter frames {meters}")
    elif args.action == "pcap":
        for _, _, _, _, _, frame in remote.read_pcap(args.pcap):
            if frame and frame[0] == remote.CMD_DELTA:
                print(remote.decode_frame(frame))


def cmd_sweep(args):
    if args.action == "global":
        report = sweep.run_global(args.host, args.device, args.out,
                                  matrix=args.matrix,
                                  snapshot=args.snapshot)
        print(f"{len(report)} batches")
    elif args.action == "196":
        sweep.run_196(args.host, args.device, args.out,
                      snapshot=args.snapshot, bind=parse_bind(args.bind))


def cmd_proxy(args):
    return proxy.main(args.arguments)


def cmd_mock(args):
    return mock.main(args.arguments)


def cmd_correlate(args):
    argv = ["correlate", args.osc, args.trace]
    if args.out:
        argv.append(args.out)
    argv += ["--window", str(args.window)]
    return correlate.main(argv)


def main(argv=None):
    parser = argparse.ArgumentParser(prog="tmremote")
    sub = parser.add_subparsers(dest="area", required=True)

    osc_parser = sub.add_parser("osc")
    osc_sub = osc_parser.add_subparsers(dest="action", required=True)
    for name in ("send", "listen", "select"):
        p = osc_sub.add_parser(name)
        p.add_argument("host")
        p.add_argument("--port", type=int, default=osc.DEFAULT_OSC_PORT)
        p.add_argument("--bind", default="0.0.0.0:9001")
        if name == "send":
            p.add_argument("address")
            p.add_argument("values", nargs="*", default=[])
        elif name == "listen":
            p.add_argument("seconds", type=float, default=1.0, nargs="?")
        else:
            p.add_argument("bus")
            p.add_argument("bank", type=int)
            p.add_argument("offset", type=int)
    osc_parser.set_defaults(func=cmd_osc)

    state_parser = sub.add_parser("state")
    state_sub = state_parser.add_subparsers(dest="action", required=True)
    p = state_sub.add_parser("show")
    p.add_argument("file")
    p = state_sub.add_parser("diff")
    p.add_argument("before")
    p.add_argument("after")
    state_parser.set_defaults(func=cmd_state)

    remote_parser = sub.add_parser("remote")
    remote_sub = remote_parser.add_subparsers(dest="action", required=True)
    p = remote_sub.add_parser("devices")
    p.add_argument("host")
    p.add_argument("--port", type=int, default=7009)
    p = remote_sub.add_parser("state")
    p.add_argument("host")
    p.add_argument("device")
    p.add_argument("out")
    p.add_argument("--port", type=int, default=7009)
    p = remote_sub.add_parser("udp")
    p.add_argument("trace")
    p = remote_sub.add_parser("pcap")
    p.add_argument("pcap")
    remote_parser.set_defaults(func=cmd_remote)

    sweep_parser = sub.add_parser("sweep")
    sweep_sub = sweep_parser.add_subparsers(dest="action", required=True)
    p = sweep_sub.add_parser("global")
    p.add_argument("host")
    p.add_argument("device")
    p.add_argument("out")
    p.add_argument("--matrix", action="store_true")
    p.add_argument("--snapshot", type=int)
    p = sweep_sub.add_parser("196")
    p.add_argument("host")
    p.add_argument("device")
    p.add_argument("out")
    p.add_argument("--snapshot", type=int, default=1)
    p.add_argument("--bind", default="0.0.0.0:9001")
    sweep_parser.set_defaults(func=cmd_sweep)

    proxy_parser = sub.add_parser("proxy")
    proxy_parser.add_argument("arguments", nargs=argparse.REMAINDER)
    proxy_parser.set_defaults(func=cmd_proxy)

    mock_parser = sub.add_parser("mock")
    mock_parser.add_argument("arguments", nargs=argparse.REMAINDER)
    mock_parser.set_defaults(func=cmd_mock)

    corr = sub.add_parser("correlate")
    corr.add_argument("osc")
    corr.add_argument("trace")
    corr.add_argument("out", nargs="?")
    corr.add_argument("--window", type=float, default=2.0)
    corr.set_defaults(func=cmd_correlate)

    args = parser.parse_args(argv)
    result = args.func(args)
    return 0 if result is None else result


if __name__ == "__main__":
    sys.exit(main())
