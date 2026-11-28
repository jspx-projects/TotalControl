# tmremote

Reusable TotalMix FX OSC and TotalMix Remote protocol tools.  One package, one
command line, one module per functional area.

| Module | Area |
|---|---|
| `osc.py` | OSC codec, transport, 1.96 pair selection |
| `state.py` | Remote state blob parse, diff and record names |
| `remote.py` | HTTP requests, control frames, UDP trace, pcap decode |
| `sweep.py` | Global channel/matrix sweeps, complete 1.96 sweep |
| `proxy.py` | Byte-exact TCP proxy for the HTTP requests and responses |
| `mock.py` | Mock Remote server: HTTP state plus the UDP session |

Run from the `tools` directory:

```text
python3 -m tmremote osc send HOST /input/0/mute 1
python3 -m tmremote osc select HOST busOutput 0 3
python3 -m tmremote state show state.bin
python3 -m tmremote state diff before.bin after.bin
python3 -m tmremote remote devices HOST
python3 -m tmremote remote state HOST "Fireface-UCX-(1)" state.bin
python3 -m tmremote remote udp trace.log
python3 -m tmremote remote pcap capture.pcap
python3 -m tmremote sweep global HOST "Fireface-UCX-(1)" out/
python3 -m tmremote sweep global HOST "Fireface-UCX-(1)" out/ --matrix
python3 -m tmremote sweep 196 HOST "Fireface-UCX-(1)" out/ --snapshot 1
python3 -m tmremote proxy --listen 7109 --target HOST:7009 --log DIR
python3 -m tmremote mock --state blob.bin --device "Fireface UCX (1)"
```

`HOST` is always an argument.  Nothing carries a desk-local address.

## Mock server

The real client can run against a mock instead of TotalMix FX:

```text
python3 -m tmremote.mock --tcp 7109 --udp 7110 \
    --state blob.bin --device "Fireface UCX (1)" --id 595027156 \
    --meters meter.bin
```

The shim moves only the TCP control connection to the mock; UDP keeps using
the real host:

```text
LD_PRELOAD=<build>/trace-net.so TM_REDIRECT_TCP_PORT=7109 \
    TOTALMIX_HOST_IP=<host> <your TotalMix Remote launcher>
```

`TM_REDIRECT_TCP_PORT` rewrites a TCP connect to port 7009 to
`127.0.0.1:<port>`.  Set `TM_REDIRECT_UDP_PORT` for the same on the UDP
channel, including a UDP socket that the client connects before sending.  The
shim is rebuilt after every edit, and `wineserver` caches the loaded copy: run
`WINEPREFIX=... wineserver -k` before relaunching, or the old shim stays in
the socket path.  `wineserver` also owns the sockets, so the shim's redirect
takes effect only after that restart.

Set `TM_TRACE_LOG` explicitly.  The default is `/tmp/tmremote.log`, and a
missing variable is easy to mistake for a silent client.

The client fetches `?t=all` when it connects and again when the device id in
`?t=deviceList` changes, so a different `--id` forces a state reload without
restarting the client.

The mock serves the HTTP path only in practice: with the TCP control
connection redirected to the mock, the client stays offline and sends no UDP
handshake, even though it accepts the device list and the state.  Run the
client against the real host and use the proxy when the UDP session has to be
live.

## OSC string rule

An OSC string is NUL-terminated, then padded to a multiple of four bytes.

```python
def pad4(data):
    return data + b"\0" * ((4 - len(data) % 4) % 4)

def enc_str(value):
    return pad4(value.encode("ascii") + b"\0")
```

`osc.enc_str` implements this.  Do not pad a bare address: the NUL is part of
the string.  Addresses whose length is already a multiple of four
(`/1/busOutput`, `/setOffsetInBank`, `/snapshot/load/1`) are the ones that
break first.

## 1.96 pair selection

`osc.Client.select` is the verified sequence:

```text
/1/busOutput 1.0
/drain
/setBankStart 0.0
/setOffsetInBank 3.0
/drain
/2/trackname   -> user 7/8
```

- Send the bus command once.
- `setBankStart` is the bank index, not a channel.  Eight pairs per bank.
- `setOffsetInBank` is the pair inside the bank.
- Send bank and offset back to back.
- Nine pairs per row: bank 0 offsets 0..7, bank 1 offset 0.
- Check `/2/trackname` before writing.  A stale or clamped selection returns
  the previous name.

Send and receive on one socket bound to port 9001.  The page-2 reply belongs
to the feedback port, not an ephemeral sender.  Do not filter feedback by the
device address alone; the reply can arrive with the host address as source.

## Capture

`capture/tm_remote_trace.c` is the timestamped `LD_PRELOAD` shim.  Build it and
set the host to trace:

```text
gcc -shared -fPIC -O2 -o tm_remote_trace.so capture/tm_remote_trace.c -ldl
TM_TRACE_HOST=HOST TM_TRACE_LOG=/tmp/tmremote.log \
  LD_PRELOAD=$PWD/tm_remote_trace.so <launch the Remote client>
```

`capture/capture.sh` captures the host pcap with full packets:

```text
TM_TRACE_HOST=HOST capture/capture.sh /tmp/tmremote.pcap
```

Decode either trace with `remote udp`, or convert the pcap with
`remote pcap`.

## Swep caution

The sweeps write the live mixer.  Keep a snapshot as the restore anchor and
check the final state from `?t=all`.  The 1.96 sweep loads snapshots 8 down to
1 and ends on the snapshot you pass with `--snapshot`.
