#!/usr/bin/env python3
"""Point a TotalMix Remote Wine prefix at one host connection.

The 2.0 client keeps a single HostPort for all host entries.  Selecting
between a local TotalControl daemon (for example 127.0.0.2:7010) and a VM
TotalMix FX host (for example <vm>:7020) therefore means rewriting the
preferences before the client starts.

Usage: tm-remote-set-host.py <wine-prefix> <host> <port>
"""
from __future__ import annotations

import os
import pathlib
import pwd
import re
import sys


def set_value(text: str, key: str, value: str, required: bool = True) -> str:
    pattern = re.compile(r'(<val\s+e="' + re.escape(key) + r'"\s+v=")[^"]*(")')
    if not pattern.search(text):
        if required:
            print(f"warning: {key} not found in the preferences", file=sys.stderr)
        return text
    return pattern.sub(lambda match: match.group(1) + value + match.group(2), text, count=1)


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    prefix = pathlib.Path(sys.argv[1]).expanduser()
    host = sys.argv[2]
    port = sys.argv[3]
    try:
        user = pwd.getpwuid(os.getuid()).pw_name
    except KeyError:
        user = os.environ.get("USER", "")
    path = (
        prefix
        / "drive_c"
        / "users"
        / user
        / "AppData"
        / "Local"
        / "TotalMixFX"
        / "rme.totalmixremote.preferences.xml"
    )
    if not path.is_file():
        print(f"warning: preferences not found at {path}", file=sys.stderr)
        return 0
    text = path.read_text(encoding="utf-8")
    text = set_value(text, "HostPort", port)
    text = set_value(text, "HostName0", host)
    text = set_value(text, "Enabled0", "1")
    for index in (1, 2, 3):
        text = set_value(text, f"Enabled{index}", "0", required=False)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)
    print(f"TotalMix Remote host: {host}:{port}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
