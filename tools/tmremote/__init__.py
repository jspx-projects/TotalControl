"""Reusable TotalMix FX OSC and TotalMix Remote protocol tools.

Functional areas:

- :mod:`osc`    OSC codec, transport, 1.96 pair selection.
- :mod:`state`  Remote state blob parse, diff and record names.
- :mod:`remote` HTTP requests, control frames, UDP trace and pcap decode.
- :mod:`sweep`  Global channel/matrix sweeps and the complete 1.96 sweep.

Read ``README.md`` first.  The OSC string rule is: NUL-terminate, then pad.
"""
__version__ = "1.0"
