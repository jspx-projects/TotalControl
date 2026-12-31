"""OSC codec and transport for TotalMix FX.

The string rule is the important part: an OSC string is NUL-terminated, then
padded to a multiple of four bytes.  Use :func:`enc_str`; never pad a bare
address.  See ``OSC-WOW.md`` in the bench tools for the failure this caused.
"""
from __future__ import annotations

import socket
import struct
import time

DEFAULT_OSC_PORT = 7001
DEFAULT_FEEDBACK_PORT = 9001


def pad4(data: bytes) -> bytes:
    return data + b"\0" * ((4 - len(data) % 4) % 4)


def enc_str(value: str) -> bytes:
    return pad4(value.encode("ascii") + b"\0")


def enc_msg(address: str, *values) -> bytes:
    tags = ","
    body = b""
    for value in values:
        if isinstance(value, bool):
            tags += "T" if value else "F"
        elif isinstance(value, int):
            tags += "i"
            body += struct.pack(">i", value)
        elif isinstance(value, float):
            tags += "f"
            body += struct.pack(">f", value)
        elif isinstance(value, str):
            tags += "s"
            body += enc_str(value)
        else:
            raise TypeError(type(value))
    return enc_str(address) + enc_str(tags) + body


def _read_str(data: bytes, off: int):
    end = data.index(b"\0", off)
    return data[off:end].decode("latin1"), (end + 4) & ~3


def parse_packet(data: bytes):
    """Yield (address, [values]) for a message or a bundle."""
    if data.startswith(b"#bundle\0"):
        pos = 8
        while pos + 4 <= len(data):
            size = struct.unpack_from(">i", data, pos)[0]
            pos += 4
            if size:
                yield from parse_packet(data[pos:pos + size])
            pos += size
        return
    if not data or data[0:1] != b"/":
        return
    address, pos = _read_str(data, 0)
    values = []
    if pos < len(data) and data[pos:pos + 1] == b",":
        tags, pos = _read_str(data, pos)
        for tag in tags[1:]:
            if tag == "f":
                values.append(struct.unpack_from(">f", data, pos)[0])
                pos += 4
            elif tag == "i":
                values.append(struct.unpack_from(">i", data, pos)[0])
                pos += 4
            elif tag in "TF":
                values.append(tag == "T")
            elif tag == "s":
                value, pos = _read_str(data, pos)
                values.append(value)
    yield address, values


class Client:
    """One UDP socket for commands and feedback.

    Send and receive on the same socket.  The page-2 reply belongs to the
    feedback port; a separate ephemeral sender can lose it.
    """

    def __init__(self, host: str, port: int = DEFAULT_OSC_PORT,
                 bind: tuple[str, int] = ("0.0.0.0", DEFAULT_FEEDBACK_PORT),
                 timeout: float = 0.15):
        self.target = (host, port)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(bind)
        self.sock.settimeout(timeout)

    def send(self, address: str, *values):
        self.sock.sendto(enc_msg(address, *values), self.target)

    def collect(self, seconds: float = 1.0, keep_meters: bool = False):
        seen = {}
        end = time.time() + seconds
        while time.time() < end:
            try:
                data, _ = self.sock.recvfrom(65535)
            except socket.timeout:
                continue
            for address, values in parse_packet(data):
                if not keep_meters and address.startswith("/1/level"):
                    continue
                seen[address] = values
        return seen

    def drain(self, seconds: float = 0.8):
        end = time.time() + seconds
        while time.time() < end:
            try:
                self.sock.recvfrom(65535)
            except socket.timeout:
                pass

    def select(self, bus: str, bank: int, offset: int) -> str:
        """Select a 1.96 pair and return its track name.

        ``bus`` is ``busInput``, ``busPlayback`` or ``busOutput``.  ``bank``
        is the bank index (0 or 1); ``offset`` is the pair inside the bank.
        """
        self.send(f"/1/{bus}", 1.0)
        time.sleep(0.12)
        self.drain(0.8)
        self.send("/setBankStart", float(bank))
        self.send("/setOffsetInBank", float(offset))
        time.sleep(0.12)
        self.drain(0.8)
        self.send("/2/trackname")
        time.sleep(0.12)
        name = ""
        end = time.time() + 1.0
        while time.time() < end:
            try:
                data, _ = self.sock.recvfrom(65535)
            except socket.timeout:
                continue
            for address, values in parse_packet(data):
                if address == "/2/trackname" and values:
                    name = str(values[0])
        return name

    def close(self):
        self.sock.close()


def pairs(bus: str):
    """Yield (bank, offset) for the nine pairs of a row."""
    for n in range(9):
        yield divmod(n, 8)
