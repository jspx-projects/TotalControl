# TotalMix Remote protocol

How TotalMix Remote reads and writes the state of TotalMix FX.

## 1. Terms

| Term | Address or shape | Definition |
|---|---|---|
| Remote server | `tcp/7009`, `udp/7009` | The service that TotalMix FX runs for TotalMix Remote |
| Remote client | — | TotalMix Remote |
| Device list | JSON array | The devices the Remote server offers |
| Device name | string | The name the Remote server gives a device |
| State blob | byte string | The complete parameter set of one device |
| Record | 8 bytes | One parameter: a 4-byte key and a 4-byte value |
| Key | 4 bytes, little-endian | Identifies the parameter |
| Property | 16 bits | The first two bytes of a key |
| Element | 16 bits | The last two bytes of a key |
| Block | 3 bits | The parameter family inside the element |
| Channel | up to 8 bits | The channel inside the element of a channel block |
| Record group | 1 bit | The storage group of a record inside the element |
| Set frame | 16 bytes | The control frame that writes one parameter |
| Sequence | 16 bits | The frame counter of the control stream or the state-delta stream |
| UDP frame | 8 bytes or more | One datagram of the UDP channel |

Tables show keys and frame bodies in **wire order**: the byte that appears
first on the wire is written first. A key `02 40 00 80` is property `0x4002`,
element `0x8040`. Do not read it as a 32-bit big-endian number.

## 2. Transport

| Port | Protocol | Role |
|---|---|---|
| 7009 | TCP | Requests, the control stream and the handshake |
| 7009 | UDP | Heartbeat, handshake and the live data channel |

The Remote client opens a TCP connection to the Remote server, sends HTTP/1.1
requests on it, and writes heartbeats on the same connection. Set frames are
written on the TCP connection or on the UDP channel. The Remote client also
binds UDP port 7009 locally and sends UDP frames to UDP port 7009 of the
Remote server. The server answers from a dynamic UDP port.

The TCP control frames start with the magic bytes `5a 64 7c`. The UDP frames
start with the byte `5a` and a two-byte nonce. The client chooses the nonce
when it opens the channel and the server echoes it. Two sessions used
`5a 0f 70` and `5a a2 26`.

## 3. Requests

| Request | Response |
|---|---|
| `GET /?t=deviceList` | JSON array: `["<device name>",<device id>]` |
| `GET /totalmix/<device>?t=all` | The state blob of `<device>` |

`<device>` is the device name with spaces replaced by hyphens and parentheses
kept, for example `Fireface-UCX-(1)`. A trailing number on `?t=all` is
accepted, for example `?t=all123`.

The Remote client polls `?t=deviceList` once per second and fetches `?t=all`
once when it connects to a device. It fetches `?t=all` again when the device
id in the device list changes.

### 3.1 HTTP framing

The client opens one TCP connection per request and sends the request line
followed by an empty line. It sends no `Host` header.

| Part | Bytes |
|---|---|
| Request line | `GET <path> HTTP/1.1` |
| End of request | `\r\n\r\n` |
| Response status | `HTTP/1.1 200 OK\r\n` |
| Response header | `Content-length: <n>\r\n` |
| End of response header | `\r\n` |
| Body | exactly `<n>` bytes |

Header names are case-insensitive; the server writes `Content-length` with a
lowercase `l`. The response carries no other header. The client reads the
body by `Content-length` and closes the connection.

The device list body is the JSON array of every device:

| Example | Length |
|---|---|
| `["Fireface UCX (1)",595027156]` | 30 |

The `?t=all` body is the state blob of one device, for example 24648 bytes
for 3081 records.

| Request | Observed reply |
|---|---|
| `?new=<n>` | Empty reply |
| `?level=<n>` | Empty reply |

Both are open items.

## 4. State blob

The state blob is a sequence of records with no header.

| Offset | Size | Content |
|---|---|---|
| 0 | 4 | Key |
| 4 | 4 | Value |

The blob is a sparse map. Its length depends on the current configuration,
because records appear and disappear with channel and matrix changes. A read
of a UCX returns 3000 to 3300 records.

### 4.1 Key

The key is two little-endian 16-bit halves.

| Bytes | Name | Meaning |
|---|---|---|
| 0..1 | property | The parameter inside the block |
| 2..3 | element | Block, channel and record group |

### 4.2 Element

| Bits | Name | Meaning |
|---|---|---|
| 15 | record group | The storage group of the record |
| 12..14 | block | The parameter family |
| 0..11 | block specific | Channel or index |

| Block | Family | Element layout |
|---|---|---|
| 0 | Input channel strip | `channel << 4`, low nibble 0 |
| 1 | Playback channel strip | `channel << 4`, low nibble 0 |
| 2 | Output channel strip | `channel << 4`, low nibble 0 |
| 3 | Settings and status | Flat index |
| 4 | Mixer cell and output fader | See §4.6 and §4.7 |
| 5 | Labels (layout and other strings) and counter | Flat index |

For a channel strip, `channel = (element >> 4) & 0xff`. Channel 16 and 17
carry their high nibble beyond the slot byte, so the same property of input 16
has element `0x0100` and of input 17 `0x0110`. A reader must not assume that
the third byte alone is the channel.

The record group splits the records of every block into two storage groups.
A given (channel, property) pair appears in exactly one group. The group is
stable per pair. It is not semantic: the same property keeps its meaning in
either group. A reader searches both element values that differ only in
bit 15. A writer uses the key the server exposes for that pair.

### 4.3 Value

The value is four raw bytes. Channel and mixer parameters use IEEE 754
binary32, little-endian. Other blocks use other value types:

| Block | Value type | Example |
|---|---|---|
| 0, 1, 2 | binary32 | Key `05 00 40 00` → `0.0` |
| 0, 1, 2 name | four ASCII bytes in a binary32 | Key `01 00 00 00` → `"ABCD"` |
| 4 | binary32 | Key `00 0e 04 40` → `-12.5` |
| 5 | four ASCII bytes | Key `15 00 00 50` → `"Mix "` |
| 5, property 0 | binary32 counter | Key `00 00 00 d0` → `9695.0` |

A reader must not assume a float for a record it has not mapped.

### 4.4 Sequence record

| Key | Value |
|---|---|
| `00 00 00 d0` | State sequence number, binary32 counter |

The value increases by one on every change of the parameter set. It is the
only record that changes without a parameter change.

### 4.5 Channel strip properties

| Block | Property | Meaning | Value |
|---|---|---|---|
| 0 | `0x0000` | Stereo link | 1 = linked |
| 0 | `0x0002` | Mute | 1 = muted |
| 0 | `0x0004` | Reference level | Integer selector |
| 0 | `0x0005` | Input gain | dB |
| 0 | `0x0007` | Phase invert | 1 = inverted |
| 0 | `0x0008` | M/S processing | 1 = on |
| 0 | `0x0009` | Width | 1 = normal, 0.62 = narrow |
| 0 | `0x000a` | PFL | 1 = on |
| 0 | `0x000b` | FX send | dB, -300 = off |
| 0 | `0x000f` | Record enable | 1 = on |
| 0 | `0x0015` | Low cut enable | 1 = on |
| 0 | `0x001b` | EQ band 1 gain | dB |
| 0 | `0x0024` | Auto level enable | 1 = on |
| 0 | `0x0025` | Dynamics enable | 1 = on |
| 1 | `0x0002` | Mute | 1 = muted |
| 1 | `0x0007` | Phase invert | 1 = inverted |
| 1 | `0x0008` | M/S processing | 1 = on |
| 1 | `0x0009` | Width | 1 = normal, 0.62 = narrow |
| 1 | `0x000b` | FX send | dB, -300 = off |
| 1 | `0x000f` | Record enable | 1 = on |
| 2 | `0x0002` | Mute | 1 = muted |
| 2 | `0x0003` | FX return | dB, -300 = off |
| 2 | `0x0011` | Talkback select | 1 = on |
| 2 | `0x0015` | Low cut enable | 1 = on |
| 2 | `0x001b` | EQ band 1 gain | dB |
| 2 | `0x0024` | Auto level enable | 1 = on |
| 2 | `0x0025` | Dynamics enable | 1 = on |
| 0, 1, 2 | `0x0001` | Name chunk 0 | Four ASCII bytes |
| 0, 1, 2 | `0x0101` | Name chunk 1 | Four ASCII bytes |
| 0, 1, 2 | `0x0201` | Name chunk 2 | Four ASCII bytes |
| 0, 1, 2 | `0x0301` | Name chunk 3 | Four ASCII bytes |

The four name records hold four ASCII bytes each, interpreted as a binary32.
The client writes all four records for one name; an unused chunk is zero.

A playback fader is not a playback-block field. It is the mixer cell from the
playback source to the selected submix, with the level in property 0 and the
pan in property 1.

The input gain is clamped to the range of the input. A write of -6.3 dB to
input 2 stored 0 dB in the sweep.

### 4.6 Mixer cell

A mixer cell stores a send from a source to a destination. The source is the
low byte of the element; the destination is the high byte of the property.
The element is `0x4000 | source`, plus the record-group and mono-block bits
of §4.11.

| Property low byte | Meaning | Value |
|---|---|---|
| 0 | Send level | dB, -300 = off |
| 1 | Send pan | -1 … 1 |
| 2 | Cell property, not identified | 0, and 65600 on one cell |

The level and the pan of one cell are in opposite record groups. A reader
must search both blocks for both records. Other property bytes exist and are
not mapped.

### 4.7 Output fader

The output fader of a channel uses block 4 with bit 9 of the element set. The
channel is the low byte of the element.

| Property | Meaning | Value |
|---|---|---|
| 0 | Output volume | dB |
| 1 | Output pan | -1 … 1 |
| 2 | Fader property | 0 in the captured states |

The volume and the pan are in opposite record groups, as in a mixer cell.

### 4.8 Verified state keys

The key is the record that the control updates.

| Control | Key | Meaning |
|---|---|---|
| Input 4 link | `00 00 40 00` | Stereo link |
| Input 4 mute | `02 00 40 80` | Mute |
| Input 4 gain | `05 00 40 00` | Gain |
| Input 4 width | `09 00 40 00` | Width |
| Input 0 mute | `02 00 00 00` | Mute |
| Input 4 send level | `00 0e 04 40` | Source 4 to destination 14 |
| Input 5 send level | `00 0e 05 c0` | Source 5 to destination 14 |
| Output 12 volume | `00 00 0c c2` | Output 12 volume |
| Output 10 pan | `01 00 0a 42` | Output 10 pan |
| Main out | `11 00 00 b0` | Monitor main out channel |
| Main out B | `12 00 00 b0` | Monitor main out B channel |
| Phones 1 | `13 00 00 30` | Monitor phones 1 channel |
| Mono | `22 00 00 b0` | Mono, 1 = on |
| Dim | `1a 00 00 30` | Dim, 1 = on |
| Dim reduction | `1b 00 00 b0` | dB |
| Recall volume | `1f 00 00 30` | dB |
| Talk channel | `28 00 00 b0` | Channel |
| Talkback | `27 00 00 b0` | 1 = on |
| Cue channel | `19 00 00 30` | Channel |
| External in | `24 00 00 b0` | 1 = on |
| External in channel | `25 00 00 30` | Channel |
| External in gain | `26 00 00 30` | dB |
| Speaker B | `17 00 00 b0` | 1 = on |
| Speaker B link | `10 00 00 30` | 0 or 1 |
| Mute FX | `20 00 00 30` | 1 = on |

A main out, main out B or phones 1 write moves the monitor assignment. The
old channel's monitor records are cleared and the new channel's records are
set. The value is the new channel. The server runs the shared Control Room
action; it does not write the selector record alone.

The master volume and dim act on the monitor output fader. In the captured
scene that is `out 6 volume` (`00 00 06 c2`).

### 4.9 Value scales

| Parameter | Scale |
|---|---|
| Fader, send level, gain | dB, `-300` means off, quantised by the device |
| Pan | `-1 … 1`, `0` is centre |
| Balance (`balpan`) | `-100 … 100` in OSC; `-1 … 1` in the state |
| Switch | `0` or `1` |

A send level write of -12.3 dB stores -12.5 dB. An output volume write of
-20.3 dB stores -20.3 dB. The quantisation is therefore per control, not a
single blob-wide rule.

### 4.10 Key symmetry

A parameter has one key, and that key and its binary32 value are identical in
the client set frame, the server state delta and the state blob. This holds
for every control in §4.8 and every channel field in §4.5.

The output fader carries the channel in two forms:

| Form | Key |
|---|---|
| Client set frame | `00 n ch 42` or `00 n ch c2` |
| State record | `00 00 ch 42` or `00 00 ch c2` |

`ch` is the output channel and `n` is `ch + 2`. The low byte of the element
holds the channel in both forms. The state record group for a channel is part
of the state key; the client form does not select it. The channel and the
value agree between the two forms.

A server matches the client form to the state record by the channel and
writes that record. A state delta may carry either form; a client applies
both.

### 4.11 Record groups and mono blocks

The fourth key byte of a mixer record carries two bits:

| Bit | Meaning |
|---|---|
| 7 | Record group |
| 0 | Mono block inside the output pair |

`parity(n)` is the number of set bits of `n` modulo two.

A channel record and an output fader share one rule.  The key is
`<property> <element>`, the element carries the channel and the block, and

```text
group = c(block) ^ parity(channel) ^ parity(property)
```

| Block | `c` | Records |
|---|---|---|
| 0 | 1 | Input channel |
| 1 | 0 | Playback channel |
| 2 | 0 | Output channel |
| 4 | 1 | Output fader, kind `0x42` |

For a channel record the channel is `element >> 4` and the element low nibble
is the record kind.  For an output fader the channel is the element low byte,
the property is `0` for the volume, `1` for the pan and `2` for property 2,
and the kind is `0x42 | group << 7`.

A mixer cell has its own rule.  The key is `00 <dest> <src> <kind>`, the
property low byte is the field (`0` level, `1` pan, `2` property 2) and the
kind is `0x40 | group << 7 | block`:

```text
group = parity(src) ^ parity(dest) ^ block ^ parity(field)
```

A writer computes the key from the parameter; no table is needed.  A reader
uses the same rule to verify a key it receives.

The rules were checked against 13621 channel and fader records and 5292 cell
records from eleven state blobs of the same unit, with no mismatch.

## 5. Control stream

The Remote client writes set frames on the TCP connection and on the UDP
channel. Each frame starts with an 8-byte header.

| Offset | Size | Content |
|---|---|---|
| 0 | 1 | Command |
| 1 | 3 | Magic `5a 64 7c` |
| 4 | 2 | Sequence, little-endian |
| 6 | 2 | Frame length in bytes, little-endian, header included |
| 8 | n | Body |

| Command | Length | Body | Meaning |
|---|---|---|---|
| `01` | 8 | — | Heartbeat, sequence 0 |
| `05` | 16 | Key and binary32 value | Set one parameter |
| `0e` | 8 | — | Sequence-bearing control frame (§5.2) |

### 5.1 Verified writes

| Control | Set frame key | State key |
|---|---|---|
| Registration at connect | `1e 00 00 b0` | Not in `?t=all` |
| Input stereo link | `00 00 40 00` | `00 00 40 00` |
| Input mute | `02 00 40 80` | `02 00 40 80` |
| Input send level | `00 0e 04 40` | `00 0e 04 40` |
| Input send level, other group | `00 0e 05 c0` | `00 0e 05 c0` |
| Output fader | `00 0e 0c 42` | `00 00 0c c2` |
| Output link | `00 00 c0 20` | `00 00 c0 20` |

The output fader is the one control whose key differs from its state record.
The control key carries the selected submix destination in the property
(`0x0e00` for destination 14). A server matches the write to the state record
by the channel and takes the record group from §4.11.

The send level and the send pan of a cell use different record groups. The
control key is the level record of the cell, so its block is `0x40` for one
source and `0xc0` for the next. The pan is the property-1 record in the other
group.

A set frame is applied when it is written to a fresh TCP connection. A frame
written to a connection that has already carried an HTTP request in the same
session was not applied in the test.

The current Remote client sends set frames on the UDP channel, not on the TCP
control stream. A UDP `0x05` frame carries one or more key/value records. The
Control Room set keys equal the state keys in §4.8. The server must accept the
UDP set path.

### 5.2 Command 0x0e

The client sends 8-byte command `0x0e` frames with a sequence number. On the
UDP channel one `0x0e` frame acknowledges each `0x0b` state delta and carries
that delta's sequence (§6.3). On the TCP control stream the client sent 72
frames with sequences 1 to 72 while it sent 230 set frames; the TCP rule is
not established.

### 5.3 Heartbeat

The client sends command `01` frames with sequence 0 on both channels. The
observed TCP rate is about 33 per second on a live connection. The UDP rate
is set by the client; the timestamped capture of a disconnected host ran at
about one per second.

## 6. UDP channel

Every UDP frame starts with the same 8-byte header as a control frame.

| Offset | Size | Content |
|---|---|---|
| 0 | 1 | Command |
| 1 | 1 | Magic byte `5a` |
| 2 | 2 | Session nonce |
| 4 | 2 | Sequence, little-endian |
| 6 | 2 | Frame length in bytes, little-endian, header included |
| 8 | n | Body |

| Direction | Command | Length | Body | Sequence |
|---|---|---|---|---|
| Client → server | `01` | 8 | Heartbeat | 0 |
| Client → server | `05` | 8 + 8 n | n key/value records; the handshake uses one | 1, 2, 3 … |
| Client → server | `0e` | 8 | Delta acknowledgement | Delta sequence |
| Server → client | `09` | 8 | Handshake acknowledgement | 1 |
| Server → client | `0b` | 8 + 8 n | State delta, n records | 1, 2, 3 … |
| Server → client | `03` | 264 or 268 | Meter frame | 0 |

The client chooses the session nonce when it opens the channel. The server
echoes it in every reply.

### 6.1 Handshake

The client sends the HTTP requests on TCP, then a UDP `01` heartbeat and a UDP
`05` frame whose body is the registration key `1e 00 00 b0` and the value 0,
the same key it writes on the TCP control stream. The server replies with
`09` and starts the meter stream.

The registration is acknowledged with `09` and echoed to every client as a
`0b` delta carrying the same record.  A session without the echo ends after a
few seconds; the client keeps re-sending the registration until it sees it.

The client binds the host port it is configured for and receives the replies
on that socket.  The server sends every reply to `<client address>:<host
port>`, not to the source port of the datagram:

| Direction | Address |
|---|---|
| Client to server | `<server>:<host port>` |
| Server to client | `<client>:<host port>` |

The reply's own source port is free; the capture shows a dynamic port (56793
and 64337 in two sessions), and a server bound to the host port is accepted
as well.

A server on the same machine as the client cannot own the host port the
client binds.  The client's socket and the server's listener would collide,
and the client reports that it cannot start on the selected port.

### 6.2 State delta

A `0x0b` frame carries one or more complete state records. Each record is the
same 8 bytes as a state-blob record: a 4-byte key and a binary32 value.

| Offset | Size | Content |
|---|---|---|
| 8 | 8 n | n records of key and value |

The server pushes a delta when a parameter changes. A capture of the matrix
sweep contained 203 delta frames, sequences 1 to 203, with 477 captured
records. The records are the same keys as the state blob. Examples from that
capture:

| Key | Meaning | Value |
|---|---|---|
| `00 02 00 c0` | Mixer cell, source 0 to destination 2, level | -20.4 dB |
| `01 00 00 c0` | Mixer cell, source 0 to destination 0, pan | -0.528 |
| `00 00 00 40` | Mixer cell, source 0 to destination 0, level | -20.4 dB |

A delta may carry a whole channel block when the topology changes. One frame
declared length 2080 and carried 259 records; the capture stored only the
first 997 bytes.

### 6.3 Delta acknowledgement

The client answers each `0x0b` delta with an `0x0e` frame that carries the
delta sequence. In the matrix capture the client sent 202 acknowledgements
for 203 deltas with matching sequences; the delta with sequence 202 was not
acknowledged.

### 6.4 Meter frame

The `0x03` body is a list of banks. Each bank is a 4-byte little-endian slot
count followed by that many four-byte slots.

| Field | Size | Content |
|---|---|---|
| Count | 4 | Number of slots in the bank |
| Slot | 4 | One meter value |

A connected capture carries three banks of 20 slots followed by a bank of
0 or 1 slots. The frame length is 264 bytes when the last bank is empty and
268 bytes when it has one slot.

| Bank | Slots | Content |
|---|---|---|
| 0 | 20 | Inputs 0..17 and two FX values |
| 1 | 20 | Playback 0..17 and two FX values |
| 2 | 20 | Outputs 0..17 and two FX values |
| 3 | 0 or 1 | Not identified |

The bank assignment is verified by the sweep. A write of -20.4 dB to mixer
destination 2, which is output 0, dropped bank 2 slot 0 from -11.7 dB to the
-32.6 dB floor, while bank 0 stayed at -6.3 dB. Bank 1 carried two active
values at -11.1 dB. Bank 3 held one value at -77.1 dB.

Each slot is one meter word.

| Bits | Content |
|---|---|
| 0..7 | Full-scale-sample count |
| 8..31 | 24-bit linear peak |

```text
level  = (word >> 8) & 0xffffff
dBFS   = 20 * log10(level / 2^23)
level 0 = below range
```

This is the 24-bit linear peak and 8-bit full-scale count shape that the UC
meter pages use for digital input records. The UCX meter page carries 20 power
words and 20 peak words for 18 channels and two FX values. The Remote bank
carries the same 20-slot channel layout with one four-byte meter word per
slot. The Remote frame combines the UCX 20-slot page layout with the UC 24-bit
meter word.

### 6.5 Rate

The client sends one `01` heartbeat and the server answers with one `03`
meter frame; the capture contained 12175 of each. The client sets the rate.
The timestamped capture of a disconnected host ran at about one pair per
second. State deltas are asynchronous.

## 7. Open items

| Item | Condition | Missing mapping |
|---|---|---|
| `?new`, `?level`, `?set` | — | Request parameters and reply |
| State delta 2080 | Server → client | One delta declared 2080 bytes and the capture stored 997; the records after the first 123 are unknown |
| Final meter bank | Meter frame | The bank of 0 or 1 slots and its -77.1 dB value |
| Meter FX slots | Meter frame | The two FX positions inside each 20-slot bank |
| Meter rate | — | The client sets the heartbeat rate; a connected capture has no timestamps |
| TCP command `0x0e` | Control stream | The acknowledgement rule for TCP set frames |
| Playback volume and pan | Playback strip | The playback fader is a matrix send to the selected submix; the playback block has no volume record |
| Playback low cut, EQ, dynamics, Auto level | Playback strip | No state change; not stored in the playback block |
| Output delay, reference level, crossfeed | Output strip | Writes produced no state change on the UCX |
| Output volume and pan scope | Output strip | A write to all 18 outputs changed seven volume and seven pan records |
| Control Room | Block 3 | Set keys equal the state keys; the selector moves the assignment; main out B and phones 1 accept `-1` as "no channel" |
| Block 3 | Settings | Fields not mapped beyond registration |
| Output fader client key | Set frame | Byte 1 is `ch + 2` on channels 0, 2, 8 and 12; the relation across every output is unconfirmed |
| Block 5 | Labels | Channel names are in the channel block name records; block 5 holds layout and other strings |
| State blob latency | — | `?t=all` can lag the mixer; the UDP delta is the live path |
| Client exit on snapshot load | Client lifecycle | The client process ends after a snapshot load; the server emits no delta and no error before the session ends |
| Registration record in the state | State blob | The registration `1e 00 00 b0` is echoed in a delta; it is absent from a captured blob, so whether it belongs to the state is open |
| Writable records | — | Some records are not writable with their state key |

## 8. Evidence

The state map and the control keys were established from captures of a
Fireface UCX with TotalMix FX and the Remote client.  The captures are kept
outside the repository.

| Capture | What it establishes |
|---|---|
| Global OSC channel sweep | every channel field, the matrix and the Control Room, one batch at a time |
| One-action runs | the key and the state change of each control |
| Client trace | the set keys, the state deltas, the meter frames and the frame sizes |
| Restore | snapshot 1 after each run |

The sweep covered every channel field for all 18 channels of each channel
type, every matrix cell and the Control Room.  Phantom power, loopback,
snapshot load and layout load were outside its scope.

The Global OSC meter feedback addressed to the OSC controller is not the
Remote UDP channel and is not part of this contract.

A capture writes every frame with an epoch timestamp and the first 4096 bytes
of payload, so a state delta fits in one record.  The frames are decoded
offline; the client is never modified.
