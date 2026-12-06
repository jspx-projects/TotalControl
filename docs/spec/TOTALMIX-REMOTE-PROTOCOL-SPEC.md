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
| 7009 | TCP | HTTP requests: device list and device state |
| 7009 | UDP | Session, set frames, state deltas and meters |

The Remote client opens TCP connections for its HTTP/1.1 requests. Every set
frame, heartbeat and delta acknowledgement travels on the UDP channel. A
capture of the Remote client driving a host contained only HTTP `GET` requests
and HTTP responses on TCP; it contained no set frame on TCP.

The client binds the Remote port number locally, for example `7020`, and
sends UDP frames from that port to the Remote server. The server addresses
every reply to `<client address>:<server port>`, independent of the client's
source port. A client that sends from an ephemeral port receives nothing
unless it also binds the Remote port number on a socket.

One machine can run the client and the server on different loopback
addresses. The server binds `127.0.0.2:<port>`, the client binds
`127.0.0.1:<port>`, and the client sends to `127.0.0.2`. The server's reply
to the port reaches the socket the client reads.

The client's HTTP state fetch and UDP frames originate from the same local
IPv4 address. The state fetch allocates the UDP entry for that address, and
a frame is accepted only when its IPv4 address matches it. A client that
binds a distinct loopback address binds it for both channels.

The server creates one connected UDP socket per client session, connected to
`<client address>:<server port>`. Every ack, meter, delta and `0x11` close
leaves on that socket. The source address is the server's own address and the
source port is ephemeral. The server does not send a second copy to the
client's source port.

The UDP frame header carries the byte `5a` after the command byte, then a
two-byte nonce (§6). The nonce is the low 16 bits of the state-session id,
little-endian. The client reads the id from the state blob it fetched and
uses that value. The server echoes the nonce in its replies.

## 3. Requests

| Request line | Response |
|---|---|
| `GET ?t=deviceList` | JSON array: the device names followed by one host id |
| `GET totalmix/<device>?t=all` | The state blob of `<device>` |
| `GET totalmix/<device>?t=all<id>` | The state blob, with the device id appended |

`<device>` is the device name with spaces replaced by hyphens and parentheses
kept, for example `Fireface-UCX-(1)`. The TotalControl server serves one
device. A state request for any other name returns `HTTP/1.1 404 Not Found`
with `Content-length: 0` and no body. The device list and the state of the
served name remain available. The client builds the URLs
`http://<host>/?t=deviceList` and `http://<host>/totalmix/<device>?t=all`; the
request line it writes has no leading slash (`GET ?t=deviceList HTTP/1.1`).
The server accepts either form.

The device list carries every device. TotalMix Remote polls it once per
second and fetches `?t=all` once when it connects to a device. It fetches
`?t=all` again with the new id appended when the device id in the device list
changes. The TotalControl client fetches the device list and the state once
at connect and follows the state deltas afterwards.

The client also builds URL templates for `?level=%d`, `?new=%d` and
`?set=%d`. The `?new` form is sent when the meter frame carries the state
hint. The TM FX 2.1 server handles only `?t=all` and `?t=deviceList`; the
other three get the empty reply, so the `?new` send has no effect on this
server. The `?level` and `?set` forms have no send site in this build.

### 3.1 HTTP framing

The server serves every request of a session on one persistent HTTP/1.1
connection. The client keeps that connection for the device list and every
state fetch, and sends `Host: <host>:<port>` with each request.

| Part | Bytes |
|---|---|
| Request line | `GET <path> HTTP/1.1` |
| Request header | `Host: <host>:<port>` |
| End of request | `\r\n\r\n` |
| Response status | `HTTP/1.1 200 OK\r\n` |
| Response header | `Content-length: <n>\r\n` |
| End of response header | `\r\n` |
| Body | exactly `<n>` bytes |

Header names are case-insensitive; the server writes `Content-length` with a
lowercase `l`. The response carries no other header. The client reads the
body by `Content-length` and sends its next request on the same connection.

The server owns ten state sessions per device. A `?t=all` request allocates
one session and sets its countdown to 750 server ticks. A registered UDP
Remote client also occupies one session. A session returns to the pool when
its countdown reaches zero. The server tick runs on a 20 ms period, so the
nominal lifetime is 15 s; the measured lifetime under the VM timer is about
26 s.

A `?t=all` request when all ten sessions are occupied returns
`HTTP/1.1 200 OK` with `Content-length: 0`. A new TCP connection does not
allocate a free session and does not bypass the pool. A client that needs
many exact state blobs waits for a session to return to the pool, or reads
the registered session's state deltas. `?t=deviceList` does not allocate a
state session and remains available while the pool is exhausted.

The device list body is the JSON array of every device name followed by one
host id:

| Example | Length |
|---|---|
| `["Fireface UCX (1)",595027156]` | 30 |
| `["Fireface UCX (1)","Fireface UC (1)",492457910]` | 48 |

The id is one host id, shared by every name in the list. The client fetches
`?t=all<id>` when the id changes. A server process start generates a fresh
id; `--id` fixes it for a development run. A restart therefore makes the
client reload the state and take the new session nonce, even when two starts
fall in the same second.

TCS advertises the name of the unit it holds. While TCS holds no unit it
answers `?t=deviceList` and `?t=all` with `HTTP 503` and an empty body. The
client then shows `(offline)` and keeps polling. The server lifecycle is
defined in [`TOTALCONTROL-SERVER-SPEC.md`](TOTALCONTROL-SERVER-SPEC.md).

The `?t=all` body is the state blob of one device, for example 24648 bytes
for 3081 records.

| Request | Observed reply |
|---|---|
| `?new=<n>` | Empty reply |
| `?level=<n>` | Empty reply |
| `?set=<n>` | Not captured |

The client carries a URL template for each form with a decimal argument. No
captured session shows it sending one. Their role and the reply to any other
caller are open items.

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
| `09 00 00 d0` | State sequence number, binary32 counter |
| `00 00 00 d0` | State-session id, 32 bits, low 16 bits are the UDP nonce |

The sequence number increases by one on every change of the parameter set. It
is otherwise stable. A `?t=all` fetch allocates a state-session id and writes
it into the block-5 subcommand 0 record; a new fetch carries a new id. The low
16 bits of the id, in little-endian order, are the UDP session nonce. The
nonce wraps with the id.

The client reads the nonce from subcommand 0, not from the state sequence at
subcommand 9. The two records are distinct.

### 4.5 Channel strip properties

The three channel blocks share one property space. A block carries only the
properties in the table; a property absent from a block has no record in that
block. A capture of one UCX state contains 54 input, 26 playback and 53
output distinct properties.

| Property | Blocks | Meaning | Value |
|---|---|---|---|
| `0x0000` | 0, 1, 2 | Stereo link | 1 = linked; 0 = split, on both channels |
| `0x0002` | 0, 1, 2 | Mute | 1 = muted |
| `0x0003` | 0, 1, 2 | FX return level | dB, -65 = off |
| `0x0004` | 0, 2 | Reference level | Integer selector; an output write changes the channel group |
| `0x0005` | 0 | Preamp gain | Raw step 0..65 |
| `0x0007` | 0, 1, 2 | Phase invert | 1 = inverted |
| `0x0008` | 0, 1, 2 | M/S processing | 1 = on |
| `0x0009` | 0, 1, 2 | Width | -1..1 |
| `0x000a` | 0, 1, 2 | PFL | 1 = on |
| `0x000b` | 0, 1 | FX send | dB, -300 = off |
| `0x000f` | 0, 1, 2 | Record enable | 1 = on |
| `0x0010` | 0 | AutoSet automatic gain reduction | 1 = on |
| `0x0011` | 0, 1, 2 | Talkback select | Channel, -1 = none |
| `0x0015` | 0, 2 | Low cut enable | 1 = on |
| `0x0016` | 0, 2 | EQ enable | 1 = on |
| `0x0017` | 0, 2 | Low cut slope | 0..3 = 6/12/18/24 dB per octave |
| `0x0018` | 0, 2 | Low cut frequency | Hz, 20..500 |
| `0x0019` | 0, 2 | EQ band 1 frequency | Hz |
| `0x001a` | 0, 2 | EQ band 1 Q | 0.7..5 |
| `0x001b` | 0, 2 | EQ band 1 gain | dB |
| `0x001c` | 0, 2 | EQ band 2 frequency | Hz |
| `0x001d` | 0, 2 | EQ band 2 Q | 0.7..5 |
| `0x001e` | 0, 2 | EQ band 2 gain | dB |
| `0x001f` | 0, 2 | EQ band 3 frequency | Hz |
| `0x0020` | 0, 2 | EQ band 3 Q | 0.7..5 |
| `0x0021` | 0, 2 | EQ band 3 gain | dB |
| `0x0022` | 0, 2 | EQ band 1 type | 0 = bell, 1 = low shelf |
| `0x0023` | 0, 2 | EQ band 3 type | 0 = bell, 1 = high shelf, 2 = low pass |
| `0x0024` | 0, 2 | Auto level enable | 1 = on |
| `0x0025` | 0, 2 | Dynamics enable | 1 = on |
| `0x0026` | 0, 2 | Auto level max gain | dB |
| `0x0027` | 0, 2 | Auto level headroom | dB |
| `0x0028` | 0, 2 | Auto level rise time | s |
| `0x0029` | 0, 2 | Compressor gain | dB |
| `0x002a` | 0, 2 | Compressor attack | Milliseconds plus one |
| `0x002b` | 0, 2 | Compressor release | Milliseconds plus one |
| `0x002c` | 0, 2 | Compressor threshold | dB |
| `0x002d` | 0, 2 | Compressor ratio | 1..10 |
| `0x002e` | 0, 2 | Expander threshold | dB |
| `0x002f` | 0, 2 | Expander ratio | 1..10 |

The EQ bands are numbered low to high. Band 1 is the low band, band 2 is the
fixed bell, and band 3 is the high band. Band 2 has no type record.

The compressor attack and release store the value in milliseconds plus one:
10 ms is `11`, and 500 ms is `501`.

A playback fader is not a playback-block field. It is the mixer cell from the
playback source to the selected submix, with the level in property 0 and the
pan in property 1.

The input gain is the raw preamp step, not dB. A Global OSC write of -6.3 dB
to input 2 stored step 0.

#### 4.5.1 Name records

| Property | Blocks | Meaning | Value |
|---|---|---|---|
| `0x0001` | 0, 1, 2 | Name chunk 0 | Four ASCII bytes |
| `0x0101` | 0, 1, 2 | Name chunk 1 | Four ASCII bytes |
| `0x0201` | 0, 1, 2 | Name chunk 2 | Four ASCII bytes |
| `0x0301` | 0, 1, 2 | Name chunk 3 | Four ASCII bytes |

The four name records hold four ASCII bytes each, interpreted as a binary32.
The client writes all four records for one name; an unused chunk is zero.

An empty name record lets the client use its built-in default for the model.
A captured UCX state had empty input and playback name records, and the client
showed its defaults such as `Mic 1` and `AN 3`. A custom name replaces the
default when the four records carry it.

Renaming input 2 to `ZCHAN2` wrote chunk 0 `ZCHA` at `01 00 10 80` and chunk 1
`N2\0` at `01 01 10 00`. The remaining chunks stayed zero.

#### 4.5.2 Input switches

The input block carries three switch properties:

| Property | Meaning | Value |
|---|---|---|
| `0x000d` | 48 V phantom power | 0 or 1 |
| `0x000e` | Instrument input | 0 or 1 |
| `0x0014` | PAD | 0 or 1 |

The key uses the channel rule of §4.11. The value is the switch state.

#### 4.5.3 Status and static properties

These properties are status or static fields. No client set for them is
observed in any capture, and the client binds no control to them. The live
state carries their values from the seed, so a served unit keeps the record
set it was seeded with.

| Property | Blocks | Captured value |
|---|---|---|
| `0x0004` | 1 | 1 |
| `0x0005` | 1, 2 | 0; 33 on outputs 8 and 10 |
| `0x0006` | 0, 1, 2 | 0 |
| `0x000c` | 0, 1, 2 | 0, and 1 on output 0 in one scene |
| `0x000d` | 2 | 0 |
| `0x000e` | 2 | 0 |
| `0x0012` | 0, 1, 2 | 0 |
| `0x0013` | 0, 1, 2 | 0 |
| `0x0014` | 2 | 0 |
| `0x0032` | 0 | 0 |

The playback block carries 26 properties: the mapped playback properties,
the name records and the status properties. It has no EQ or dynamics
records; playback DSP is not stored in the playback block.

#### 4.5.4 Room EQ and crossfeed output properties

The output block of a device with Room EQ carries these properties in
addition to the properties of §4.5. The model profile controls whether the
range is present.

| Property | Meaning |
|---|---|
| `0x0034` | Crossfeed selector |
| `0x0035` | Room EQ enable |
| `0x0036` | Room EQ delay |
| `0x0037`..`0x0051` | Nine Room EQ bands |
| `0x0052` | Band 1 type |
| `0x0053` | Band 8 type |
| `0x0054` | Band 9 type |

The nine bands are band-major: property `0x0037` is band 1 frequency,
`0x0038` band 1 Q, `0x0039` band 1 gain, `0x003a` band 2 frequency, and so on
through band 9 gain at `0x0051`. Bands 1, 8 and 9 carry a type record; bands
2..7 have a fixed type.

| Band | Frequency | Q | Gain | Type |
|---|---:|---:|---:|---:|
| 1 | 50 Hz | 0.7 | 0 dB | 1 |
| 2 | 100 Hz | 5 | 0 dB | fixed |
| 3 | 150 Hz | 5 | 0 dB | fixed |
| 4 | 200 Hz | 5 | 0 dB | fixed |
| 5 | 250 Hz | 5 | 0 dB | fixed |
| 6 | 300 Hz | 5 | 0 dB | fixed |
| 7 | 400 Hz | 5 | 0 dB | fixed |
| 8 | 600 Hz | 5 | 0 dB | 0 |
| 9 | 800 Hz | 0.7 | 0 dB | 1 |

Frequency spans 20..20000 Hz, Q spans 0.4..9.9, gain spans -20..20 dB and
delay spans 0..42.5 ms in 0.01 ms steps. The type selector spans 0..3. The
values follow the band-major order: `0x3c` is band 2 gain, `0x3f` band 3
gain, `0x4e` band 8 gain and `0x51` band 9 gain.

The 33 properties of one output pair are split between the pair's two channel
element values by the record-group rule; together they carry every property
of the table above. The offline UFX III state carries the range on 94 output
pairs, the offline UCX II state on 20, and the offline UFX state on none.
Every pair in the UFX III and UCX II states matches the table defaults.

Room EQ presets are the `0x00e0` name table of §4.12.1.

Open item: the meaning of the type codes 1, 2 and 3.

#### 4.5.5 Channel Layout hide state and layout mask

Two channel properties carry the layout preset state.

| Property | Blocks | Meaning | Value |
|---|---|---|---|
| `0x0030` | 0, 1, 2 | Hide state | `1` hidden, `-1` shown, `0` default |
| `0x0033` | 0, 1, 2 | Layout mask | Bits 0..5 are Layout 1..6 |

A layout edit writes `0x0030` for every displayed channel, not only the
changed one.  A hidden channel carries `1`; a shown channel carries `-1`; a
state that has not been configured carries `0`.  The UCX state in the capture
carried 27 displayed channels across the three families.

`0x0033` is a six-bit mask on the channel.  A layout store sets the bit of
the stored layout on every member channel.  The bit is carried on both
channels of a linked pair, including the hidden side.  A channel that belongs
to Layout 1 and Layout 2 carries `3`.

The layout name slots are `0x2014`..`0x2019` (§4.12.1).  The store and recall
actions are `0x000f` and `0x000e` (§4.12.3).  The Remote applies the served
hide state to its channel view, so the host and Remote keep the same mixer
layout.

The host owns the Mixer/Matrix hide state.  The Remote's Channel Layout
dialog edits only the external-controller hide columns (MIDI and OSC
controllers 1..4); those flags are a separate record set and do not change
`0x0030` or `0x0033`.  The open item for that record set is in §4.12.4.

### 4.6 Mixer cell

A mixer cell stores a send from one source to one output channel. The key is
`00 <dest> <src> <kind>`.

| Key byte | Meaning |
|---|---|
| 0 | Field: 0 send level, 1 send pan, 2 cell flag bitmask |
| 1 | Destination: 0 = Main Out; `2 + 2p + s` = hardware output pair `p`, channel `s` |
| 2 | Source: mono channel index within its source block |
| 3 | `0x40 | group << 7 | source block` |

Destination 0 is the Main Out monitor bus. The hardware output pairs start at
destination 2, so the UC's nine pairs occupy destinations 2 … 19. The Main
bus is a stereo destination addressed by its base channel 0, and it carries
the cells of the output pair assigned as Main Out. A write to either
destination reaches the same model cells, so both records change together.

Bit 0 of the kind byte is the source block: 0 addresses a hardware input,
1 addresses a software playback. Input 4 and playback 4 therefore have the
same source byte and differ in the kind byte. Bit 6 is always set for a
cell. Bit 7 is the odd-parity bit of the four-byte key (§4.11); it is not a
parameter.

A linked pair is addressed by its even base channel and stands for both
channels. An unlinked pair is addressed per channel. A linked output pair is
addressed by its even base channel; a split output pair has one destination
channel per record.

| Property low byte | Meaning | Value |
|---|---|---|
| 0 | Send level | dB; -64.9 is the lowest routed cell; -65 and below removes the routing; -300 = off; -293.98 = a created split cell with no routing |
| 1 | Send pan | -1 … 1 |
| 2 | Cell flag bitmask | Bit 6 (`64`) = Solo; 0 = no solo. Other bits are unmapped; one captured cell carried 65600 |

The level and the pan of one cell are in opposite record groups. A reader
must search both blocks for both records. Other property bytes exist and are
not mapped.

#### Link rebuild

A link write stores the written channel's field-0 leaf. The cell values
change in the same write when the value changes and the channel is the even
member of its pair. The odd member stores its link leaf only. A write that
keeps the stored value changes nothing.

An input or playback link write (`0x14001fa19`) rebuilds the written pair's
cells at every destination row `d = 2 … out+1`, skipping an odd row of a
linked destination pair. The written pair base is `channel & ~1`. The even
source's cell at `(d, base)` supplies the amplitude `amp = amp(level)` and the
pan `P`.

A join value skips the input pair that contains the block-3 `0x0028` Talk
Channel or `0x0029` Listen Channel. Those are the monitoring sources, so their
pairs keep their split state.

The host preference `ResetBalPan` centres the pans instead of writing hard
left/right. When it is set, the split rebuild writes `0` on both blocks and a
join writes balance `0`. The default is off.

| Split value | Even source level | Even pan | Odd source level | Odd pan |
|---|---|---|---|---|
| linked destination | `20·log10(amp·low)` | -1 | `20·log10(amp·high)` | +1 |
| split destination | `20·log10(amp·low·0.5)` | 0 | `20·log10(amp·high·0.5)` | 0 |

`low = min(1, 1 − P)` and `high = min(1, 1 + P)`. The odd source's own level
is not read.

A join value uses `amp_e = amp(L_even)`, `amp_o = amp(L_odd)` and
`max = max(amp_e, amp_o)`. The balance is `amp_e ≤ amp_o ? 1 − amp_e/amp_o :
amp_o/amp_e − 1`. The level is `20·log10(max)`, plus `6.02` at a split
destination. Both source channels receive that level and balance at `d`.

An output link write (`0x140020405`) rebuilds every source into the written
channel's destination pair. The even member's write runs the rebuild; the odd
member stores its link leaf only. The normaliser reads the even row.

| Split value | Result |
|---|---|
| linked source pair | level `= even-row level + 6.02` (the offset is 0 with M/S) on both rows; pans `-1` on the even row and `+1` on the odd row; the even flags leaf is copied to the odd leaf |
| split source pair | `even = 20·log10(amp·sin((1 − P)·π/4))`, `odd = 20·log10(amp·sin((P + 1)·π/4))`; pans and flags unchanged |

| Join value | Result |
|---|---|
| linked source pair | level `= (L_even + L_odd)/2 − 6.02` (the offset is 0 with M/S), pan `= (P_even + P_odd)/2`; one cell on the even row |
| split source pair | level `= 10·log10(10^(L_even/10) + 10^(L_odd/10))`, pan `= (P_even + P_odd)/2`; one cell on the even row |

The pair mirror (`0x140009d10`, called with `1`) copies the even source's
level, pan and flags to the odd source for every linked source pair at every
served row. It also folds the Main-bus column of a linked output pair. A
split source pair is not mirrored.

An input or playback link write recomputes the Main display for the written
pair. An output link write recomputes it for every source. The output fader
and the Main-bus column are unchanged by Reset Mix 4, 5 and 6.

A direct client cell write stores the sent level, pan and flags leaf. The
state builder serves that leaf directly; it does not project a split offset or
a hard pan at read time.

A cell pan write on a split destination sets that mono block's pan field. It
does not change the block's level, and the other block keeps its own level
and pan. A Main cell write shifts every routed send by the delta, and the Main
bus audio follows the fader on the assigned Main Out pair. A linked source
pair is addressed by its even base channel; an odd key is not applied.

The client sets Solo on the cell of the current submix. TCS solos the source
in that destination pair and silences every other source into the same pair.
Other pairs keep their mix. Bit 6 is set only on the cells of the soloed pair.

A captured UC state shows the straight-playback default: playback pair `p`
is at destination `2 + 2p`, the Main bus at 0 carries every playback, and the
phones pair (AN 7/8) is hardware pair 3 at destination 8.

The Main bus is a separate destination. Every captured state (UC, UCX II and
UFX) carries the same default cells for it: every hardware input at -65 dB
and every playback at 0 dB. The output pair assigned as Main Out keeps its
own cells; the Main bus does not copy them. TCS serves the Main bus from its
own cells, keeps the assigned pair's cells unchanged, and writes the Main
levels to that pair's DSP coefficients.

A loopback measurement on the UCX confirms the audio path: with the Main bus
assigned to AN 5/6 and playback pair 0 routed to it, a Main cell change from
0 dB to -6 dB attenuated the loopback output by 0.5013 (-6.00 dB) on both
channels.

### 4.7 Output fader

The output fader of a channel uses block 4 with bit 9 of the element set. The
channel is the low byte of the element.

| Property | Meaning | Value |
|---|---|---|
| 0 | Output volume | dB |
| 1 | Output pan | -1 … 1 |
| 2 | Fader group mask | bits 12–15 Fader Groups 1–4; bit 16 Free FaderGroup; 0 = no group |

Verified by a TMFX state diff after editing Fader Group 1: the member
channels moved from `0` to `4096` (`0x1000`), and the previous members moved
back to `0`.

The volume and the pan are in opposite record groups, as in a mixer cell.

#### 4.7.1 Fader click, the current submix and the group mask

A click on a fader sends its property-2 record.  The key's high property byte
is the selected submix destination at the click:

| Fader | Key | Selection byte |
|---|---|---|
| Output fader | `00 <dest> <channel> <0x42 \| group << 7>` | The clicked output's destination |
| Input or playback fader | `00 <dest> <source> <0x40 \| group << 7 \| block>` | The submix already shown |

Destination `0` is the Main bus.  Hardware destinations start at `2` and
follow the host's output display order.  Only a click on an output fader
selects a submix.  A click on an input or playback fader carries its cell's
destination in the key but does not change the selection.

The host serves the last output-fader selection as block-5 property `0x0032`.
The record value is a 32-bit integer stored as binary32, not a source index
and not a page number.  A Remote with Follow Submix of Host reads it.  The
server updates it from the destination byte of an output fader property-2
set and leaves it unchanged for an input or playback cell set.

A Remote's own output-fader or channel click selects the submix in that
client's view and sends no record of its own.  The selection is client-local:
a bare click changes no host state, and several clients keep independent
views.  Follow Submix of Host makes a client follow the host selection.

A plain click changes only the selection.  It does not add or remove a group
member.  A member click leaves the mask at its current value; a non-member
click leaves it at zero.  Membership changes in a host Groups card edit, and the
free-group bit changes on a shift-click.

The property-2 value is a mask:

| Bits | Meaning |
|---|---|
| 12..15 | Fader Groups 1..4 |
| 16 | Free (shift-click) fader group |
| Other | The cell's other flags; bit 6 is Solo |

A cell property-2 value carries the same group bits and keeps the Solo bit.
A host Groups card edit writes the mask to the member's cell at the selected
submix.  An input or playback member therefore has one cell record per
submix; the same source in another submix is a different record.  The
block-3 properties `0x000b`..`0x000e` report Fader Groups 1..4 as enabled
and `0x000f` reports the free group.

A fader move reads the moved cell's own property-2 mask.  It selects every
stored group whose bit is set in that mask and moves each other cell whose
mask shares the bit by the same dB delta.  The free group follows bit 16 and
excludes a cell that belongs to an enabled stored group.  The block-3 stored
group flags qualify the free group; they are not the stored-group move
selector.  The block-3 `0x000f` record is the free-group enable: a host
shift-click group that is on serves `0x000f = 1` and bit 16 on its members,
and turning the group off serves `0x000f = 0`.  This is the law of the host functions `model_setter`
(`0x14001d9a0`) and `cell_followup` (`0x14001bf10`).

The host owns group membership.  The Remote's Groups card displays the host
groups and can use them, but it does not add or remove members.  The Remote
manual states that groups can only be stored by TotalMix FX in a Workspace on
the host computer.  The host writes the mask; the server stores the membership,
serves the mask and moves the members.  The Remote colours the member faders
from the served mask and the block-3 flags.

The Remote's Groups card writes only the block-3 enable flag and sends no
membership record.  The client writes a fader record only when the fader value
changes; a bare touch or click writes no record.  Group membership is
therefore host state that the host supplies.

### 4.8 Verified state keys

The key is the record that the control updates.

| Control | Key | Meaning |
|---|---|---|
| Input 4 link | `00 00 40 00` | Stereo link |
| Input 4 mute | `02 00 40 80` | Mute |
| Input 4 gain | `05 00 40 00` | Gain |
| Input 4 width | `09 00 40 00` | Width |
| Input 0 mute | `02 00 00 00` | Mute |
| Input 4 send level | `00 0e 04 40` | Input source 4 to hardware pair 6, left |
| Input 5 send level | `00 0e 05 c0` | Input source 5 to hardware pair 6, left |
| Playback 0 send level | `00 0a 00 c1` | Playback source 0 to hardware pair 4, left |
| Input 0 PFL | `0a 00 00 80` | 1 = PFL on |
| Input 0 solo | `02 02 00 40` | Source 0 to hardware pair 0, left; cell bit 6: 64 = solo on, 0 = off |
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
| Live Mode, PFL replaces Solo | `23 00 00 30` | 1 = on |
| Exclusive Solo/PFL | `41 00 00 b0` | 1 = on |

A main out, main out B or phones 1 write moves the monitor assignment. The
old channel's monitor records are cleared and the new channel's records are
set. The value is the new channel. The server runs the shared Control Room
action; it does not write the selector record alone.

The master volume and dim act on the monitor output fader. In the captured
TCS-state that is `out 6 volume` (`00 00 06 c2`).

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

`ch` is the output channel. `n` is the destination index of §4.6 for the
submix selected in the client view; it is not part of the control, and the
server matches the write by `ch`. The low byte of the element holds the
channel in both forms. The state record group for a channel is part of the
state key; the client form does not select it. The channel and the value
agree between the two forms. A capture showed `n = ch + 2` for a hardware
pair and `n = 0` for the Main bus, so `n` follows the selected submix, not
the channel.

A server matches the client form to the state record by the channel and
writes that record. A state delta may carry either form; a client applies
both.

A linked output pair has one fader. A fader write for either side applies the
same dB offset to both channels, preserving their balance difference: the
server writes both `0x1a` output levels and both `0x12` masters. An unlinked
pair writes the single channel.

State serialization follows the same rule. A linked pair emits one fader
record on its left channel; its pan property is the pair balance. A split
pair emits one fader record for each channel. Both channels carry the balance
the pair held when it split, so a split pair that was at a non-zero balance
shows the same pan on both channels. A later fader-pan write on a split pair
changes the addressed channel's balance.

A silent pair keeps its last balance. The two zero levels no longer carry the
ratio, so a move out of silence rebuilds both channels from the stored
balance; the second channel does not stay at zero.

### 4.11 Record groups and the key parity bit

The fourth key byte of a mixer record carries three things:

| Bit | Meaning |
|---|---|
| 7 | Odd-parity bit of the four-byte key |
| 6 | Set for every mixer cell |
| 0 | Source block: 0 = hardware input, 1 = software playback |

A channel record and an output fader share the same group rule in bit 7.
`parity(n)` is the number of set bits of `n` modulo two. The key is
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
is the record kind. For an output fader the channel is the element low byte,
the property is `0` for the volume, `1` for the pan and `2` for property 2,
and the kind is `0x42 | group << 7`.

A mixer cell has its own rule. The key is `00 <dest> <src> <kind>`, the
property low byte is the field (`0` level, `1` pan, `2` property 2) and the
kind is `0x40 | group << 7 | source block`:

```text
group = parity(src) ^ parity(dest) ^ source block ^ parity(field)
```

The group bit is the bit that makes the 32-bit key have odd parity. The host
validates that parity when it applies a set frame; a value written with the
wrong group bit is ignored. A writer computes the bit from the parameter, and
a reader uses the same rule to verify a key it receives.

The rules were checked against 13621 channel and fader records and 5292 cell
records from eleven state blobs of the same unit, with no mismatch. The mixer
cell rule was confirmed against the TotalMix FX 2.1 server: the set-frame
parser masks the kind byte to its low two bits, and the state-record builder
sets bit 7 from the parity of the whole key.

### 4.12 Block 5 table

Block 5 is one flat table. Its element is `0x5000` or `0xd000`; the property
is the table index. The record group follows the table index:

```text
group = 1 ^ parity(property)
```

A TCS-state carries 1012 block 5 records:

| Region | Records | Role |
|---|---:|---|
| Scalars | 20 | Sequence counter, action scalars, monitor scalars and current submix |
| Named slots | 944 | 118 slots, eight four-byte chunks each |
| Layout names | 48 | 6 slots, eight four-byte chunks each |

The scalar records are properties `0x0000`..`0x0012` and `0x0032`.
Property `0x0000` with element `0xd000` is the protocol sequence counter. A
client set to this key is the undo command.
Property `0x0032` is the current submix destination, the last fader click's
selection byte (§4.7.1).
Properties `0x001e`..`0x0029` are Control Room records written by the server
state builder.

A workspace state is the state the application loads for Offline Device Setup.
It carries 1027 records: the same 1012 plus fifteen Control Room records. The
fifteen are the eleven scalars at `0x001e`..`0x0023` and `0x0025`..`0x0029`,
and the talk-channel name at `0x0024` with chunks at `0x0124`, `0x0224` and
`0x0324`. The three offline workspace states carry all fifteen. Every live UC
state measured carries the 1012 records, including states with non-default
Control Room values.

### 4.12.1 Named slots

A named slot is a 32-byte buffer carried in eight records:

```text
property = base + 0x100 * chunk + slot
```

| Base | Slots | Default name |
|---|---:|---|
| `0x0014` | 8 | `Mix 1`..`Mix 8` |
| `0x0080` | 16 | `EQ Preset 1`..`EQ Preset 16` |
| `0x0090` | 16 | `Dynamics Preset 1`..`Dynamics Preset 16` |
| `0x00a0` | 16 | `Reverb Preset 1`..`Reverb Preset 16` |
| `0x00b0` | 16 | `Echo Preset 1`..`Echo Preset 16` |
| `0x00c0` | 30 | `<Empty>` |
| `0x00e0` | 16 | `Room EQ Preset 1`..`Room EQ Preset 16` |
| `0x2014` | 6 | `Layout 1`..`Layout 6` |

Chunk `c` holds bytes `4 * c` through `4 * c + 3` of the buffer. The name is
the NUL-terminated prefix. Bytes after the terminator are opaque server state
and the client preserves them. A name comparison uses the prefix only. A name
write replaces the new prefix and its terminator; it does not clear the old
suffix beyond the terminator.

The 32-byte slot is the name buffer. The EQ, Dynamics, Reverb, Echo and Room
EQ preset values are a separate preset pool; they are not stored in the slot
tail. A Reset Mix opcode does not write the block-5 named slots.

The server sends every slot, so each table is a complete list rather than a
delta. A `Mix` slot is a mixer snapshot; the label is independent of the
snapshot content.

### 4.12.2 Name set keys

The server keeps one eight-chunk name buffer. A chunk write updates the
buffer at that index. A chunk-7 write commits the whole buffer, tail
included, to the slot of the chunk-7 key. A sequence that stops before chunk
7 changes the buffer and commits no slot; the buffer persists into the next
sequence. A name chunk of another slot between a slot's chunks replaces the
buffer at that index.

The client compares the 32-byte name of a slot with its cached copy. When the
name differs, it writes all eight chunks of the slot in ascending order,
chunk 0 first and chunk 7 last. The set key is the state key of the chunk.
The element carries the group bit of the chunk property. The eight chunks may
span frames. Other record types may sit between them.

The client writes all eight chunks of a slot, even when only one chunk
differs. The server's state diff carries only the chunks whose stored value
changed.

| Table | Base property | Slots |
|---|---|---:|
| Snapshots | `0x0014` | 8 |
| Layouts | `0x2014` | 6 |
| EQ presets | `0x0080` | 16 |
| Dynamics presets | `0x0090` | 16 |
| Reverb presets | `0x00a0` | 16 |
| Echo presets | `0x00b0` | 16 |
| Room EQ presets | `0x00e0` | 16 |

The chunks of a slot are at `+0x100`, `+0x200`, … `+0x700` from its base
property. The record group of each chunk selects the element high byte
(`0x50` or `0xd0`).

Verified renames:

| Table | State key | Before | After |
|---|---|---|---|
| EQ preset 1 | `0x50000080` | `EQ P` | `ZEQ` |
| Dynamics preset 7 | `0xd0000096` | `Dyna` | `ZDYN` |
| Snapshot 2 | `0x50000015` | `Mix ` | `ZSNA` |
| Layout 2 | `0xd0002015` | `Layo` | `ZLAY` |

The Dynamics rename also changes chunk 4 of the slot. That chunk is byte 16
of the same name buffer.

Every block 5 record is a scalar, a name chunk or a layout chunk. Assigning a
preset writes the destination channel's DSP records and its `0x0032` layout
record, and rewrites the name-buffer tail of the preset slot.

Channel strip names are the name records of the channel blocks in §4.5.1.

### 4.12.3 Action scalars

Some block 5 scalars are commands from the client to the host. They travel as
ordinary set records in a `05` frame and are not stored as state.

| Property | Action | Wire set key | Value |
|---|---|---|---|
| `0x0000` | Undo (client) | `00 00 00 d0` | 0.0; the redo command was not captured |
| `0x0005` | Reset command | `05 00 00 d0` | Reset selector, see §4.12.6 |
| `0x0006` | Reset channel names / total-reset flag | `06 00 00 d0` | 0.0 |
| `0x0007` | Snapshot store | `07 00 00 50` | Zero-based snapshot slot `0`..`7` |
| `0x0008` | Snapshot recall | `08 00 00 50` | Zero-based snapshot slot `0`..`7` |
| `0x000e` | Layout recall | `0e 00 00 50` | Zero-based layout index `0`..`5` |
| `0x000f` | Layout store | `0f 00 00 d0` | Layout index `1`..`6`; observed 1, 2 and 5 |
| `0x000a` | Preset recall | `0a 00 00 d0` | Family offset + zero-based slot |
| `0x000b` | Preset store | `0b 00 00 50` | Family offset + zero-based slot |
| `0x000c` | Factory preset apply | `0c 00 00 d0` | `channel * 1000 + factory index` |

The sample rate is the block-5 status record `04 00 00 50`.  Its value is an
index into the client rate table: 0=32k, 1=44.1k, 2=48k, 3=64k, 4=88.2k,
5=96k, 6=128k, 7=176.4k, 8=192k.  The host writes it from the current device
rate; a rate change is an ordinary state delta.

The reset channel names action writes an empty name prefix into every channel
strip name. It leaves each old suffix after the terminator unchanged. It does
not write the block-5 named slots.

The client undo button sends the sequence key `00 00 00 d0` with value 0.0.
The server must treat that set as an undo command, not as a sequence write.
The redo command is not captured.

The actions are consumed. A snapshot recall sets block 3 property `0x0000`
to the one-based slot and changes TCS-state; the `0x0008` record itself
stays at its previous value. The store action captures the current state into
the slot without changing the mixer.

Properties `0x0001`..`0x0003`, `0x0009`, `0x000d`, `0x0010`..`0x0014`
and the remaining scalars are not yet classified. They are not the DUREC
transport. The recorder UI descriptor table at `0x14017ddc0` is a UI label
table; its indices are not wire block 5 properties. The client serializer
writes `0x50000010` with `12345.0` in a send/retry path; its action is open.
DUREC transport framing remains open and is not exercised by the UC or UCX.

The client descriptor table names `Position`, stop, play, pause, record,
previous, next, Play Mode and Record Mode, but no captured set record maps
those UI controls to block 5. Do not assign the recorder UI labels to block 5
properties without a capture.

### 4.12.4 Snapshot and Channel Layout commands

The snapshot and Channel Layout commands use the action scalars above. The
snapshot content and Channel Layout content are host state. They are absent from `?t=all`,
which carries only the slot names.

A Channel Layout store (`0x000f`) captures the current `0x0030` hide state into
the layout slot and sets the slot's bit in `0x0033` on every member channel.  A
Channel Layout recall (`0x000e`) writes the stored hide state into `0x0030`.
Channel Layout state is not part of the mixer undo stack; undo restores the
mixer, not the channel layout.

Open item: the record set of the external-controller hide flags (MIDI and
OSC controllers 1..4).  The Remote's Channel Layout dialog edits those flags;
they are separate from the host Mixer/Matrix hide state in `0x0030` and the
layout mask in `0x0033`.

### 4.12.5 Preset and factory commands

The client stores and recalls user presets with the block 5 action scalars
`0x000b` (store) and `0x000a` (recall). The value is the family offset plus
the zero-based slot.

| Family | Offset | Store key | Recall key |
|---|---:|---|---|
| EQ | 0 | `0b 00 00 50` | `0a 00 00 d0` |
| Dynamics | 100 | `0b 00 00 50` | `0a 00 00 d0` |
| Reverb | 200 | `0b 00 00 50` | `0a 00 00 d0` |
| Echo | 300 | `0b 00 00 50` | `0a 00 00 d0` |
| Room EQ | 400, expected | `0b 00 00 50` | `0a 00 00 d0` |

Observed values:

| Action | Value |
|---|---:|
| EQ store preset 1 | `0x000b` = 0.0 |
| EQ recall preset 3 | `0x000a` = 2.0 |
| EQ recall preset 10 | `0x000a` = 9.0 |
| Dynamics store preset 2 | `0x000b` = 101.0 |
| Dynamics store preset 3 | `0x000b` = 102.0 |
| Dynamics recall preset 3 | `0x000a` = 102.0 |
| Reverb recall preset 11 | `0x000a` = 210.0 |
| Echo recall preset 1 | `0x000a` = 300.0 |

The action value encodes the target channel and the family:

```text
value = group * 1_000_000 + channel * 1000 + family * 100 + slot
```

`group` is the channel block (0 input, 1 playback, 2 output), `channel` is
the channel within that block, `family` is 0 EQ, 1 Dynamics, 2 Reverb,
3 Echo or 4 Room EQ, and `slot` is 0..15. Reverb and Echo are block-3
properties, so their actions carry group 0 and channel 0.

A store copies the live values of the family's property list into the slot.
It changes no mixer value and emits no delta. A recall writes the slot values
through the ordinary setters, so the changed records appear in the delta. The
preset pool is host state; it is not a block-5 slot. The 32-byte block-5 slot
is only the name.

A factory preset is applied with property `0x000c`. The value is
`group * 1_000_000 + channel * 1000 + family * 100 + one-based factory index`.

| Family | Offset |
|---|---:|
| EQ | 0 |
| Dynamics | 100 |
| Reverb | 200 |
| Echo | 300 |
| Room EQ | 400, expected |

| Factory preset | Family | Channel | Value |
|---|---|---|---:|
| Wah | EQ, index 10 | Mic 1/2 (0) | 10.0 |
| Wah | EQ, index 10 | AN 3/4 (2) | 2010.0 |
| Compactor | Dynamics, index 3 | AN 1/2 (0) | 103.0 |

The factory index is the one-based position in the family table. The factory
names and the preset values are host data and are not part of the state blob.
The host tables are at `0x1401ec230` (EQ), `0x1401eb530` (Dynamics),
`0x1401ec410` (Reverb), `0x1401ebfb0` (Echo) and `0x1401eb210` (Room EQ).

A factory preset selection does not enable the processor. Enabling is a
separate channel record: EQ enable `0x0016` = 1.0 and Dynamics enable
`0x0025` = 1.0.

Block-3 properties `0x002c`..`0x0040` are the Reverb and Echo parameters.
They are served as ordinary settings records and also drive the device DSP.
The served value is the stored value; the descriptor table is only the reset
baseline. A store or recall uses the same property list for the Reverb
(`0x002d`..`0x0039`) and Echo (`0x003b`..`0x0040`) families.

### 4.12.6 Reset commands

The `Options > Reset Mix` menu writes block 5 property `0x0005` with a
value. A Reset Mix opcode does not write the channel names. Reset channel
names is a separate action and writes only `0x0006` = 0.0.

The value is two independent axes:

```text
family   = value / 1000
selector = value % 1000
```

The selector chooses the channel field pass and the link transition. The
family chooses the matrix, width and monitor transition. The handler is a
transition table over those axes, not a menu switch.

#### Field pass

| Selector | Fields | Notes |
|---|---|---|
| 0 | none | the family pass still runs |
| 1, 3, 7 | `0x15..0x2f` | EQ and dynamics |
| 2 | `0x00..0x54` | full strip |
| 8 | `0x00..0x34` | output field `0x05` skipped |
| 4, 5, 6 | none | link pass instead |

Every field pass also writes four leaves outside the range for every input
and playback: `0x0b` FX send off, `0x09` width 1, `0x07` phase 0, `0x08`
M/S 0. Outputs write `0x03` FX return `-65`, `0x07` phase 0 and `0x34` Room
EQ. Selector 3 writes output `0x0c` instead of `0x34`.

#### Link pass

| Selector | Inputs | Playbacks | Outputs |
|---|---|---|---|
| 4 mono | every channel split | every channel split, monitor pairs kept | every channel split, monitor pairs kept |
| 5 stereo | even channels joined, two monitor input pairs kept | every even channel joined | every even channel joined |
| 6 ADM | every channel split | every even channel joined | every even channel joined |

A link rebuild runs only when the link value actually changes. A write that
keeps the value does not rebuild the pans.

#### Family pass

| Family | Matrix clear | Width | Straight routing | Monitor |
|---|---|---|---|---|
| 0 | no | no | no | no |
| 1 | yes | yes | no | no |
| 2 | yes | yes | yes | no |
| 3 | yes | yes | yes, family-3 exception | no |
| 4 | no | no | no | yes |
| 5 | yes | yes | yes | yes |

The matrix clear writes level `-300` dB, pan `0` and flags `0` for every
input and playback source. The straight playback routing then writes level
`0`, pan `0` and flags `0` into each routed cell; it does not write the split
display offset or a hard pan. A cell the routing does not touch keeps the
clear value. The state builder reads these stored leaves directly. It does
not clear the extra Main-bus source row.
The Main display of a source is the highest routed send level, floored at
the host display default `-65` dB. Its pan is the mean of the contributing
destination pans. A hit contributes a pan only when the source pair is linked
or the destination pair is linked; a split source into a split destination
contributes to the level maximum but not to the pan mean. A source with no
routing shows `-65` dB and pan `0`, for hardware inputs and playbacks alike. `-65` dB is a display default
for the unrouted state, not a reachable fader position: the fader stops at
`-64.8` dB. The matrix cell off value is `-300` dB, and a cell is removed
when its level reaches the bottom of the fader range.

The scan covers the destination pairs the model presence row declares. On
the UCX at layout 5 that is display pairs 0..6, wire destinations 2..15. An
odd destination of a linked output pair does not contribute. A destination
whose level is at or below `-200` dB does not contribute. A destination whose
output strip No Trim field (`0x0012`) is set does not contribute. A write to
the output No Trim field recomputes the Main display for every source. The
input source selected as the Listen Channel keeps its stored Main display
value; the scan does not recompute that source.

The monitor pass clears the Main-bus source cells and then writes MainChannel
`-10` dB and MainBChannel/Phones `-20` dB. The served output fader is the
Main-bus send level to that output. Selector 3 takes the clear branch without
the monitor levels, so every output fader, including Main Out, is 0 dB.

#### Value table

| Value | family | selector | Field pass | Link | Matrix/width | Monitor | Settings |
|---|---:|---:|---|---|---|---|---|
| 1000 | 1 | 0 | none | none | clear | none | no |
| 2000 | 2 | 0 | none | none | clear + straight | none | no |
| 3000 | 3 | 0 | none | none | clear + straight, family-3 exception | none | no |
| 4000 | 4 | 0 | none | none | none | Main recall, others 0 dB | no |
| 1 | 0 | 1 | `0x15..0x2f` + extras | none | none | none | no |
| 7 | 0 | 7 | `0x15..0x2f` + extras | none | none | none | no |
| 4 | 0 | 4 | none | mono | none | none | no |
| 5 | 0 | 5 | none | stereo | none | none | no |
| 6 | 0 | 6 | none | ADM | none | none | no |
| 5002 | 5 | 2 | `0x00..0x54` + extras | factory | clear + straight | Main recall, others 0 dB | yes |
| 5003 | 5 | 3 | `0x15..0x2f` + extras | none | clear + straight | every output 0 dB | no |

The settings pass resets block-3 indices 1..64 from the descriptor defaults,
sets the 32 monitor reset flags, and runs the model-class output Room EQ
pass. The Control Room indices are part of that range. The factory MainChannel
is profile data; on the UCX it is channel 6.

The menu item text is presentation. The value's family and selector are the
normative transition, and the table above is the measured host behaviour. On
the UCX value 1 and value 7 have the same served effect because the UCX does
not expose Room EQ.

#### Open items

| Item | Observation | Missing mapping |
|---|---|---|
| Menu-name mapping | The client constants and the host case order are not proven to follow the visible menu order for the effects group. TCS applies the value transition, not the name | A host probe per value settles the names |
| Room EQ class | The UCX does not expose it. The reset handler runs a model-class output pass on models that do | The UCX II and UFX III class range |
| Meter pre/post | `0x001e` is present only on a unit with the capability | The capability test |
| Empty name bank | The 30 slots at base `0x00c0` carry the name `<Empty>` | Their role and the client action that renames them |
| Name tail | The bytes after each name terminator are preserved unchanged and vary with the server state | Their fields |
| Action scalars | Snapshot, layout, preset, factory, reset and undo commands are decoded, property `0x0004` is the sample-rate code, and property `0x0032` is the current submix destination. Properties `0x0001`..`0x0003`, `0x0009`, `0x000d` and `0x0010`..`0x0014` remain unclassified | Their classification and, for DUREC, the transport framing |
| Page navigation | The client page control scrolls the channel list locally and sends no record | None |

### 4.13 Block 3 table

Block 3 is one flat table. Its element is `0x3000` or `0xb000`; the property
is the table index. The server transmits a fixed list of 63 properties:

| Range | Properties |
|---|---:|
| `0x0000`..`0x001b` | 28 |
| `0x001e`..`0x0020` | 3 |
| `0x0022`..`0x0041` | 32 |

Property `0x001e` is present when the device reports the meter pre/post
capability. The table then carries 63 records; without the capability it
carries 62. The property list is the same for every model. Model features
live in the output block as documented in §4.5.4.

The record group follows the table index:

```text
group = 1 ^ parity(property)
```

This was checked against all block 3 records in 358 captured states with no
mismatch.

| Property | Meaning | Captured value |
|---|---|---|
| `0x0000` | Current Preset | A snapshot recall sets it to the one-based slot; a set stores the value and changes no other record. The client does not write it |
| `0x0001` | Mute Global | 1 = enabled |
| `0x0002` | Solo Global | 1 = enabled |
| `0x0003`..`0x0006` | MuteGroup 1..4 | 1 = active |
| `0x0007`..`0x000a` | SoloGroup 1..4 | 1 = active |
| `0x000b`..`0x000e` | FaderGroup 1..4 | 1 = active |
| `0x000f` | Free FaderGroup | 1 = active |
| `0x0010` | LinkMainAB | 1 = Speaker B linked |
| `0x0011` | MainChannel | Channel |
| `0x0012` | MainBChannel | Channel, -1 = none |
| `0x0013`..`0x0016` | Phones1Chan..Phones4Chan | Channel, -1 = none |
| `0x0017` | SpeakerBSelect | 1 = Speaker B on |
| `0x0018` | CueChannel | Channel, -1 = none |
| `0x0019` | CueToChannel | Switch 0..4: 0 = Main Out, 1..4 = Phones 1..4 |
| `0x001a` | DIM Enable | 1 = on |
| `0x001b` | DIM Level | dB |
| `0x001e` | HW Pre Post | 1 = post; present with the meter pre/post capability |
| `0x001f` | Recall Level | dB |
| `0x0020` | Mute FX | 1 = on |
| `0x0022` | Mono Main Out | 1 = on |
| `0x0023` | PFL Mode | 1 = PFL replaces Solo |
| `0x0024` | External In | 1 = on |
| `0x0025` | External In Chan | Channel |
| `0x0026` | External In Gain | dB |
| `0x0027` | Talkback | 1 = on |
| `0x0028` | Talk Channel | Channel |
| `0x0029` | Listen Channel | Channel |
| `0x002a` | Talk Dim | dB |
| `0x002b` | Listen Dim | dB |
| `0x002c` | Reverb Enable | 1 = on |
| `0x002d` | Algorithm | Selector |
| `0x002e` | Pre Delay Time | Milliseconds |
| `0x002f` | Low Cut Freq | Hz |
| `0x0030` | High Cut Freq | Hz |
| `0x0031` | Attack Time | Milliseconds |
| `0x0032` | Hold Time | Milliseconds |
| `0x0033` | Release Time | Milliseconds |
| `0x0034` | Room Scale | Scale |
| `0x0035` | Reverb Time | Seconds |
| `0x0036` | Reverb Damp Frq | Hz |
| `0x0037` | Smoothness | Amount |
| `0x0038` | Reverb Volume | dB |
| `0x0039` | Reverb Stereo Width | Width |
| `0x003a` | Echo Enable | 1 = on |
| `0x003b` | Echo Type | Selector |
| `0x003c` | Echo Delay Time | Milliseconds |
| `0x003d` | Echo Feedback | Amount |
| `0x003e` | Echo HighCut | Hz |
| `0x003f` | Echo Volume | dB |
| `0x0040` | Echo Stereo Width | Width |
| `0x0041` | PFL Solo Exlusive | 1 = exclusive |

The property names and ranges come from the server descriptor template at
`0x1401e8f60` (66 entries of `0x5c` bytes). Each entry carries the property
index, the label, the minimum, the maximum, the default, the step, the flags,
the scale and the type. The runtime descriptor table is at model `+0x12c00`,
66 entries of `0xc8`; the current value is at entry `+0`. The template is
copied to `this+0x11444`.

The default is the third float of an entry. A captured offline state matches
the template default for every transmitted property, except the phone channel
assignments `0x0013` and `0x0014`, which carry the workspace assignment.

`CueToChannel` is a switch, not an output channel. Value 0 selects the
current Main Out assignment; values 1..4 select the Phones 1..4 assignments.
The host resolves the selected assignment to an output pair when Cue or PFL
engages. Reassigning Main Out moves target 0; reassigning a Phones channel
moves its target. An unset target serves 0, the factory default.

The Control Room Main is always a stereo path. Assigning a display pair to
`0x0011` selects its base channel and writes the base output link record as
linked in the same delta. A pair that was split is relinked by the
assignment:

```text
00 00 <base> 20 = 1.0      output link, base channel
11 00 00 b0    = <base>    MainChannel
```

The odd channel's strip and cells leave the served state while the pair is
linked; the client rebuilds the pair from the base link record. The value of
`0x0011` is the base display channel, not the odd channel and not an internal
DSP block.

Main Out is always assigned. A clear request (`0x0011 = -1`) leaves the
current assignment in place, and a stored state without a Main assignment
serves the profile factory pair. The Remote derives the Control Room section
from this assignment, so an unassigned Main would leave it empty.

The same rule governs `0x0012` and `0x0013`..`0x0016` (Main B, Phones 1..4).
For each of these properties the host reads the base channel's output link
leaf and, when it is split, writes it as linked before storing the assignment.
A monitor pair cannot be split while it is assigned: a split write on that
pair is refused. The host applies the rule in the shared block-3 setter. The
served value of a Phones assignment is the base display channel, even when a
client writes the odd channel.

`0x0018` follows the output whose submix Cue is listening to: the display
channel of the cued output, or `-1` when no output is cued. A linked pair
serves its base channel; a split pair serves the cued side. The output strip's
Cue record (`0x000a`) runs the shared Cue action: the device copies the
output's submix into the Cue/PFL target and restores it on release. Cueing the
target itself is refused. A settings pass that resets the block-3 table writes
`0x0018 = -1`; it releases the active cue and clears the served channel.

Group actions set the MuteGroup, SoloGroup and FaderGroup flags. The Reverb
and Echo properties carry the values of the current page. Both are live
state.

A group enable flag is host state. Setting or clearing it changes only the
flag record; the served channel mute records stay individual. The client
renders the member channels from its own group membership. The host applies
the mute group to the device as an override.

For a fader group, the block-3 flag reports the group as enabled and excludes
its members from the free group.  The move selector is the fader property-2
mask of the moved cell (§4.7.1).

The block 3 set key equals the state key. A direct set of `00 00 00 b0` to 1
and `02 00 00 30` to 1 changed the state.

Open items: the non-snapshot bit pattern of `0x0000` and any client rendering;
the Talkback and External In control keys.

The sample rate is the block-5 status record `04 00 00 50`. Its value is an
index into the nine-rate table: 0=32k, 1=44.1k, 2=48k, 3=64k, 4=88.2k,
5=96k, 6=128k, 7=176.4k, 8=192k. The server writes it from the current model
rate; a rate change is an ordinary state delta. A saved status record is not
reused. Clock source and pitch belong to the driver and are not records of
this protocol.

## 5. Set frames

The Remote client writes set frames on the UDP channel. Each frame starts
with an 8-byte header.

| Offset | Size | Content |
|---|---|---|
| 0 | 1 | Command |
| 1 | 1 | Magic byte `5a` |
| 2 | 2 | Session nonce |
| 4 | 2 | Sequence, little-endian |
| 6 | 2 | Frame length in bytes, little-endian, header included |
| 8 | n | Body |

| Command | Length | Body | Meaning |
|---|---|---|---|
| `01` | 8 | — | Heartbeat, sequence 0 |
| `05` | 8 + 8 n | n key/value records | Set parameters; a new sequence |
| `07` | 8 + 8 n | n key/value records | Internal retransmit request; the sender writes it as `05` with the same sequence |
| `0e` | 8 | — | Delta acknowledgement; the delta sequence |

The set sequence is a 12-bit counter. `05` increments it. The 2.0 client
keeps the pending body and requests a retransmit with the internal `07`
type; the sender writes that frame on the wire as `05` with the unchanged
sequence. A `05` frame whose sequence equals the previous accepted set
sequence is a retransmit: the host does not apply its parameter records
again and still acknowledges it. A retransmit that carries the registration
record is still echoed in a `0b` delta; only the parameter records are
suppressed. The `0e` frame carries the sequence of the `0b` delta it
acknowledges.

The nonce is chosen by the client for the session; the server echoes it. A
TCP control frame is recognised by the command byte, not by a fixed magic.
TotalMix FX 2.1 acknowledges the session registration (`1e 00 00 b0`) with
`09` and sends no `0b` delta for it. The client marks the session live on the
acknowledgement. A server may also echo the registration record in a `0b`
delta; the client treats that record as ordinary state.

### 5.1 Verified writes

| Control | Set frame key | State key |
|---|---|---|
| Registration at connect | `1e 00 00 b0` (block 3, property `0x1e`, group 1; value 0) | Not in `?t=all` |
| Input stereo link | `00 00 40 00` | `00 00 40 00` |
| Input mute | `02 00 40 80` | `02 00 40 80` |
| Input send level | `00 0e 04 40` | `00 0e 04 40` |
| Input send level, other group | `00 0e 05 c0` | `00 0e 05 c0` |
| Input solo | `02 02 00 40` (value 64 on, 0 off) | `02 02 00 40` |
| Output fader | `00 0e 0c 42` | `00 00 0c c2` |
| Output link | `00 00 c0 20` | `00 00 c0 20` |

The output fader is the one control whose key differs from its state record.
The control key carries the selected submix destination in the property
(`0x0e00` for destination 14). A server matches the write to the state record
by the channel and takes the record group from §4.11.

The send level and the send pan of a cell use different record groups. The
control key is the level record of the cell. Its kind byte differs between
adjacent sources because the parity bit changes with the source index. The
pan is the property-1 record in the other group.

A `09` acknowledgement confirms that the server accepted the frame. The
server withholds the origin session's own written parameter records; a client
that needs the applied value reads the full state. Records the transition
derives from the write (a relinked pair, the Main row, a cue target, cells and
balances) are not the client's own records and are sent to every session,
including the origin. Other sessions receive all changed records in their
`0b` deltas. The server may apply the frame after it acknowledges it; §5.5
defines the apply order.

An acknowledged set whose written values the server keeps is a result, not a
lost frame. The server sends no delta for a value it already holds. The client
reads the full state before it decides, and it sends the set again only when
the acknowledgement is missing.

A set that changes a parameter writes the device. A set to the value the
parameter already holds writes nothing. The model apply does not wait for a
device write. The device write and the `0b` delta both follow the set and are
produced by later server passes; the first delta of the session is not a
precondition for a set.

A UDP `0x05` frame carries one or more key/value records. The server
acknowledges it with `09` when it accepts the frame and queues it for the
serialized apply (§5.5). The resulting `0b` delta is sent when the next
heartbeat `01` arrives. A client that sends sets but no heartbeat receives
the acknowledgement and no delta. A live client with meter frames sends one
heartbeat per 30 ms tick (§5.3), so the delta follows within about one tick.
The Control Room set keys equal the state keys in §4.8.

## 5.0 Timing

The timings below were measured with the client and the server on separate
hosts and the device attached to the server host. The USB and network captures
were aligned on absolute time.

| Event | Measured |
|---|---|
| Set frame to `09` acknowledgement | within 1 ms |
| Set frame to the device `0x17` write | 34 ms to 45 ms typical; up to 424 ms under load |
| First `0b` state delta after registration | 0.13 s to 0.73 s |
| `0b` state delta cadence while the session is open | 110 records every 180 ms |

The device write is issued below the server's model layer, so the delay
follows the server's load. The `0x17` device write of a phantom pair reached
the device 34 ms after the set that turned it on and 38 ms after the set that
turned it off. The server serialises the two writes; a rapid on/off pair
still produces both writes.

### 5.2 Commands 0x07, 0x0e and 0x11

The client sends `0e` on the UDP channel to acknowledge each `0b` state
delta. The sequence is the delta's sequence (§6.3).

The client requests a pending-set retransmit through the internal `07`
type. The sender writes the frame as `05` with the pending sequence, so
command `07` does not appear on the wire in the 2.0 client. A `09`
acknowledgement with that sequence completes the set.

The server retransmits an unacknowledged `0b` delta as another `0b` with the
same sequence. It waits five heartbeats, retransmits up to fifteen times,
then closes the session. The server can also close a session directly with
`11`; the client then stops the session and keeps no state.

### 5.3 Heartbeat

The client timer runs at 30 ms. Each tick runs the session tick, the meter and
UI update, then the state-change flush, in that order.

The client sends command `01` frames with sequence 0. The session tick sends a
heartbeat when its heartbeat counter is zero and then loads 3; otherwise it
decrements the counter. A full state, a state delta or a meter frame sets the
counter to zero. A live session whose meter frames arrive therefore sends one
heartbeat per tick, about 30 ms. A session without meter frames sends one
heartbeat every four ticks, about 120 ms.

The sender also skips two heartbeat calls after a send. A received meter frame
clears that skip counter. A heartbeat drains the server's pending delta queue.
A TCP control session carries heartbeats at the same rate. The timestamped
capture of a disconnected host ran at about one per second.

The session tick also increments a watchdog counter. At 250 ticks the client
re-registers the session. At the 30 ms tick this is 7.5 s.

### 5.4 Set batching

The client keeps one change bit per state record. Each timer tick, after the
session tick, it builds one set body from every set bit and clears the bits as
it serialises them. It sends the body as `05`. A tick with no set bit sends
nothing.

The client keeps at most one set in flight. While a set is pending, the flush
does not build a new body; new changes accumulate in the change bits. A `09`
acknowledgement with the pending sequence frees the body, and the next tick
sends the accumulated records as one batch.

A pending body is retransmitted as `05` with the same sequence after five
waiting ticks; the sixth tick sends the retransmit. The client makes up to
fifteen retransmits. It then resets the model and ends the session; when no
UDP data has ever arrived it also shows the no-UDP-data message. The set
opportunity is one per timer tick when the acknowledgement is immediate; the
acknowledgement, not a fixed delay, sets the rate.

### 5.5 Server apply order

The server separates accepting a set from applying it.

- The receive path decodes the set and sends `09` with the set sequence when
  it accepts the set.
- One apply worker applies accepted sets in receive order. The worker is the
  only writer to the backend model.
- The apply updates the model and returns. The device write is a separate
  downstream consumer: it coalesces pending state by device key, keeps ordered
  actions as barriers, and drains at the device rate. A state fetch reads the
  model and never waits for a device write.
- A `?t=all` fetch waits for the apply barrier: every set the receive path
  accepted before the request has reached the model and the change log. The
  fetch then allocates its state session at the end of the log. The returned
  state holds those sets, and the session receives only later changes as
  deltas.
- After a set applies, the records it wrote are queued to every other live
  session. The origin session receives no echo of its own written records.
  Records the transition derives from the write are queued to every live
  session, including the origin. The registration record is echoed to the
  origin session only.
- Every set, device poll and load reconciles each link leaf from the device.
  A join or split law runs only for a pair whose link actually changed; a
  stale cache cannot keep serving a link the device does not have.
- A device-originated record is queued to every live session.
- A session's queued records are sent as one `0b` delta on its next heartbeat,
  in apply order.
- A session that fell behind the change-log ring is resynced from the model
  with the complete served state, or closed when that state does not fit one
  frame (§6.2).
- A repeated sequence is acknowledged and not queued for apply.
- A repeated frame that carries the registration record still queues the
  registration echo; only its parameter records are suppressed.
- A set that carries only the registration record takes the direct path and
  is echoed without the apply worker.
- A heartbeat is answered while an apply runs. The meter frame is built from
  the last meter body, and a device-change poll that cannot take the backend
  is skipped until the next heartbeat.
- A slow apply does not close the session. The session closes on the 2 s
  inactivity timeout, a delta body at or above `0xff00` bytes, and the delta
  retransmit rules.
- If the apply worker is unavailable, the receive path applies the set
  itself instead of dropping an accepted set.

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
| Client → server | `05` (retransmit) | 8 + 8 n | Same body and sequence as the pending set | The pending sequence |
| Client → server | `0e` | 8 | Delta acknowledgement | Delta sequence |
| Server → client | `09` | 8 | Set acknowledgement | Set sequence |
| Server → client | `0b` | 8 + 8 n | State delta, n records | 1, 2, 3 … |
| Server → client | `0b` (retransmit) | 8 + 8 n | The pending state delta, repeated | The pending delta sequence |
| Server → client | `03` | 264 or 268 | Meter frame | 0 |
| Server → client | `11` | 8 | Session close | 0 |

The nonce is the low 16 bits of the state-session id. The state response
carries the id in the block-5 record with subcommand 0; the client stores that
value and sends it in every UDP frame. The server echoes it in every reply.
A new `?t=all` fetch allocates a new state session and therefore a new nonce.

A state delta is one datagram. A Total Reset produced one delta of 363
records, 2912 bytes. The client reads a datagram of up to 65535 bytes.

A set frame is one datagram and its length field is 16 bits, so it carries at
most 8191 records. The measured host accepted a set of 2000 records, 16008
bytes including the header. The server receive buffer covers the full 16-bit
frame length.

The client selects the device by the name in the device list. A device name
the client does not recognise as the name it saved for the host stays
unregistered: the client fetches the state but sends no UDP frame. The
matching name, for example `Fireface UCX (1)`, starts the registration and
the meter stream. The server echoes the magic in every reply.

### 6.1 Handshake

The client sends the HTTP requests on TCP, then a UDP `01` heartbeat and a UDP
`05` frame whose body is the registration key `1e 00 00 b0` and the value 0.
The key is block 3, property `0x1e`, record group 1. The heartbeat and the
registration carry the nonce of the state session from the state response
(§6.1.1). The client binds the Remote port number for replies. The TotalMix FX
server accepts the session from that port, replies there with `09`, and starts
the meter stream and the state deltas.

The server answers every registration with `09`. The `09` completes the
pending set and frees its retransmit body; it does not clear the session
watchdog. A `0b` state delta clears the watchdog. The client retransmits the
registration as `05` with the same sequence until the acknowledgement arrives;
TotalMix FX 2.1 sends no registration delta. The TCS server also echoes the
registration record in a `0b` delta, and a client treats it as ordinary state.
A session that receives no state delta for 250 session ticks re-registers; at
the 30 ms tick this is 7.5 s. A set is accepted before the first delta, and a
set that changes a parameter writes the device (§5.1).

The server sends every reply to `<client address>:<server port>`:

| Direction | Address |
|---|---|
| Client to server | `<server>:<server port>` |
| Server to client | `<client>:<server port>` |

The reply's own source port is free; the capture shows a dynamic port (56793
and 64337 in two sessions), and a server bound to the host port is accepted
as well.

A server never sends a reply to its own bound address. A copy sent there
returns on the receive path as a frame from the server itself, opens a
session against itself, and consumes the receive budget that belongs to the
client.

On one machine the client and the server use the same port number on
different loopback addresses. The server binds `127.0.0.2`; the client binds
`127.0.0.1` and sends to `127.0.0.2`. The client's sending socket source is
`127.0.0.1:<host port>`, and the server's reply to the host port reaches the
socket the client reads. The client starts on the selected port without a
service warning. A server bound to the wildcard address would collide with
the client's `127.0.0.1` bind.

### 6.1.1 Session creation

A `?t=all` response creates the Remote connection.

- The server allocates one of ten state sessions for the device. The
  response carries its 16-bit id in the block-5 subcommand 0 record
  (`00 00 00 d0`). The state sequence is the separate subcommand 9 record
  (`09 00 00 d0`).
- The server allocates one of thirty UDP session entries for the client IPv4
  address and that id. The entry owns a connected UDP socket to
  `<client IPv4>:<server port>`.
- The client stores the id from the state response and uses its low 16 bits
  as the UDP nonce.
- A UDP frame is accepted when its nonce and client IPv4 address match a
  live UDP session entry. The UDP source port is not part of the key.
- The client sends a heartbeat and then the registration set. The server
  starts the meter stream on the first heartbeat and acknowledges the
  registration.

### 6.1.2 Simultaneous clients

The model is shared; the connection state is per session.

| Per-session state | Content |
|---|---|
| state session | session id, full-state body, delta buffer, change-log cursors |
| UDP session entry | device, nonce, client IPv4, last set sequence, delta sequence, reply socket |
| delta sequence | The next `0b` sequence for this session |
| outbox | Records waiting for this session's next heartbeat |

Each client owns its own view: the selected submix, the window layout and the
meter display. A client's output-fader or channel click selects a submix in
that view and sends no record, so the click does not move another client or
the host. The host selection is host state served as block-5 property
`0x0032`; a client follows it with Follow Submix of Host. The shared model
carries the mixer, routing and host configuration.

A record applied by a set carries the origin session index. A delta sent to
another session carries that record. A delta sent to the origin session does
not carry it. A device-originated record has no origin and reaches every
session. A new state session starts its change-log cursor at the end of the
log after its state fetch's apply barrier, so it receives only changes made
after the fetch and never replays a set the returned state already holds.

An origin session is caught up when its cursor equals the change-log write
position. The server advances that cursor past each record the session writes
itself, so a fast writer does not fill its own delta backlog. A session with
an unread record keeps its cursor and does not skip that record.

### 6.1.3 Limits and eviction

| Object | Limit | Removed when |
|---|---|---|
| state session | 10 per device | 750 server ticks (15 s at the 20 ms tick) |
| UDP session entry | 30 per process | 20 housekeeping ticks (2 s at the 100 ms tick) without a sent frame |
| TCP connection | 100 per process | 50 housekeeping ticks (5 s at the 100 ms tick) |
| delta body | `0xff00` bytes | the server sends `11` and frees the session |
| unacknowledged delta | 5 heartbeats and 15 retransmits | the server frees the session |

The server clears the UDP entry's 2 s countdown on every frame it sends. A
live client's heartbeat produces a meter frame, so the entry stays while
heartbeat traffic continues. The same heartbeat sets the state session's
countdown to 250 server ticks (5 s). A live client therefore keeps its state
session while it heartbeats. An HTTP fetch that sends no heartbeat releases
its state session after the 750-tick allocation countdown (15 s).

The ten state sessions are per device. When all ten are occupied, `?t=all`
returns `200 OK` with a zero-length body. A state session lives 15 s from its
allocation; a client can therefore hold more than one while it refetches.

A state session whose UDP entry has expired is abandoned: the client never
registered it. The next fetch reuses an abandoned slot before it returns the
empty body, so a reconnecting client cannot fill the pool with dead fetches.

### 6.1.4 Device change

A server that changes the unit it serves closes every live session with `11`
carrying the session nonce. The client returns to the state-fetch state,
fetches the device list and state, and registers against the new unit. The
server drops sets accepted for the previous unit; they are not applied to the
new unit.

A session that stays open across a device change keeps receiving meter frames
and state deltas. Those frames keep the client live, so it does not refetch
the state and does not register again.

### 6.1.5 Shutdown

A server that stops closes every live session with `11` carrying the session
nonce before it exits. The client returns to the state-fetch state. The next
server start supplies a new state session and nonce, so the client registers
against the new process.

### 6.2 State delta

A `0x0b` frame carries one or more complete state records. Each record is the
same 8 bytes as a state-blob record: a 4-byte key and a binary32 value.

| Offset | Size | Content |
|---|---|---|
| 8 | 8 n | n records of key and value |

The server queues a delta when a parameter changes and sends the queue on the
next heartbeat. A server tick runs every 20 ms and refreshes the change
buffer; the `0b` body is built when the heartbeat drains the queue. A session
has at most one state delta in flight.

The server keeps a 4096-entry ring of changed-record descriptors. An applied
record advances the ring and records the session that applied it. At drain
time the server copies the entries accumulated since that session's previous
send into the pending buffer. A state fetch waits for the apply barrier, so a
set accepted before the fetch is part of the fetched state and is not replayed
through the ring. When a session's cursor falls below the oldest ring entry,
the server sends the complete served state as one `0b` delta and moves that
session's cursor to the end of the log. The resync body carries every served
record except the sequence record and the session-id record. The server sends
`11` and frees the session when the delta body reaches `0xff00` bytes.
A capture of the matrix sweep contained 203 delta frames, sequences 1 to 203,
with 477 captured records. The records are the same keys as the state blob.
Examples from that capture:

| Key | Meaning | Value |
|---|---|---|
| `00 02 00 c0` | Mixer cell, source 0 to destination 2, level | -20.4 dB |
| `01 00 00 c0` | Mixer cell, source 0 to destination 0, pan | -0.528 |
| `00 00 00 40` | Mixer cell, source 0 to destination 0, level | -20.4 dB |

A delta may carry a whole channel block when the topology changes. A frame of
259 records is 2080 bytes; a capture with a short snaplen stored only the
first 997 bytes.

The server also sends a `0b` delta when the device changes on its own: the
front panel, another controller or the unit's state stream. It polls the
device model, compares it with the state last handed out, and sends the
changed records on a heartbeat, at most every 100 ms. These records use the
state keys, the same form as the state blob. The poll excludes the sequence
record and absorbs the client's own writes into its baseline, so a client
write is not echoed back; a device change on another key is still sent.

### 6.3 Delta acknowledgement

The client answers each `0x0b` delta with an `0x0e` frame that carries the
delta sequence. The delta sequence is twelve bits: the server writes
`(sequence + 1) & 0x0fff`, so it wraps from 4095 to 0. The client and the
server compare the low twelve bits of the acknowledgement.

In the matrix capture the client sent 202 acknowledgements for 203 deltas
with matching sequences; the delta with sequence 202 was not acknowledged.

### 6.4 Meter frame

The `0x03` body is a list of banks. Each bank is a 4-byte little-endian slot
count followed by that many four-byte slots.

| Field | Size | Content |
|---|---|---|
| Count | 4 | Number of slots in the bank |
| Slot | 4 | One meter value |

A connected capture carries three banks of 20 slots followed by a fourth
section. The three banks are the meter banks:

| Bank | Slots | Content |
|---|---|---|
| 0 | 20 | Inputs 0..17 and two FX values |
| 1 | 20 | Playback 0..17 and two FX values |
| 2 | 20 | Outputs 0..17 and two FX values |

The fourth section is a 4-byte entry count followed by that many 4-byte
entries. An entry carries a channel index in byte 2 and two signed byte
values; the client uses the two values in its meter level calculation, so
the entries are per-channel meter calibration, not meter words. A capture
carries 0 or 1 entries. After the entries an optional dword `1` makes the
client request `?new`; the TM FX 2.1 server does not handle that request.

The bank assignment is verified by the sweep. A write of -20.4 dB to mixer
destination 2, which is output 0, changed bank 2 slot 0 and left bank 0
unchanged. Bank 1 carried two active values.

Each meter slot is one meter word.

| Bits | Content |
|---|---|
| 0..7 | Over flag: 0 or 1 |
| 8..19 | Peak level, 12-bit code |
| 20..31 | RMS level, 12-bit code |

A level code is signed with a bias of `0x800` and a step of 0.1 dB:

```text
dB   = (code - 2048) * 0.1
code = round(dB * 10) + 2048
```

The RMS code is sine-normalised: it adds 3.01 dB to the true RMS, so a
full-scale sine reads 0.0 dBFS and a full-scale square reads +3.0 dBFS.
Code `0x030` is the silent sentinel at -200.0 dBFS.

The host resolves the full-scale sample count against its over threshold and
sets the over flag to 1 when the channel is over. The frame carries the flag,
not the count.

The bank counts are dynamic. A frame carries one slot per channel of the
device it serves, so the counts follow the model: the UCX sends 20 per bank
(264 bytes) and a device with 94 channels per bank sends 1152 bytes. The
client's per-bank meter array holds 258 slots.

The slots inside a bank follow the device's TotalMix row order, not its DSP
order. The UCX DSP pair order is Phones-first; its row is AN 1/2, AN 3/4,
AN 5/6, PH 7/8, SPDIF, AS 1/2, ADAT 3/4..7/8. The device meter read returns
the row order. The server writes each output reading to the slot of the same
row and applies no pair remap.

The block 0/1/2 name records are empty unless the user renamed a channel; the
client then draws its own factory table for the model. The server writes the
empty value for a factory name.

The frame carries no version or layout field. The client therefore decodes it
with the table of its own build. TotalMix Remote 1.43 against a TotalMix FX
2.1 host receives byte-identical frames and renders the levels on the wrong
channels with false over indicators; TotalMix Remote 2.0 against the same host
renders them correctly. The bank structure, the little-endian bank counts and
the reply routing hold for both. A client and a host of different generations
are not a meter reference.

### 6.5 Rate

The client sends one `01` heartbeat and the server answers with one `03`
meter frame; the capture contained 12175 of each. The client sets the rate
with its 30 ms timer. A received meter frame resets the heartbeat counter, so
a live session sends one heartbeat per tick and receives one meter frame per
heartbeat. A timestamped connected capture carried heartbeats at a 30 ms
interval. The timestamped capture of a disconnected host ran at about one
pair per second. State deltas are asynchronous.

### 6.6 Server startup state

The server is the host: it holds TCS-state and the client mirrors it. The
client never supplies the initial state. TCS-state, its file and its default
are defined in [`TOTALCONTROL-SCENE-SPEC.md`](TOTALCONTROL-SCENE-SPEC.md).

At open TCS restores TCS-state, compares it with the unit's captured
pre-connect state, and only then writes the complete mixer to the unit: every
crosspoint, every output level and the loopback bank. A state loaded from a
saved document carries the level each Control Room action produced, so a load
skips the level-moving actions (Recall and Dim) and keeps their level records.
A client action after the load still runs the action.

TCS-state is kept per unit under
`<data>/state/state-<unit-key>.tcstate`, where `unit-key` is the canonical
model and serial. `--state` seeds the per-unit file once; later starts load it
without a flag. TCS saves at most once a minute while the state is dirty,
immediately when a client session disconnects, on USB removal, on a unit
switch and on SIGTERM/SIGINT. A missing or invalid TCS-state is replaced by
the default TCS-state. The Total Mixer Reset default is the zero-configuration
seed.

The saved blob is the model serialization plus every seed key the serializer
does not emit. Those keys (channel status properties, block-3 fields and
cells outside the model) are kept opaquely. The state is complete relative to
the client seed, not a decoded TotalMix FX workspace. The client view
survives a restart; the mapping work for those records remains open.

### 6.7 Connection states

The client has two state machines: the transport session state and the visible
title state. The host's window title is a third, independent state.

#### Transport state

| State | Value | Meaning |
|---|---|---|
| live | 0 | Heartbeat and set traffic |
| fetch in flight | 1 | One `?t=all` request is issued |
| fetch needed | 2 | Build `?t=all` and issue it |

- State 2 moves to 1 when the request is issued.
- State 1 moves to 0 when the state response is applied. The client stores the
  nonce and starts the registration.
- A fetch that closes without a usable state response leaves the session in
  state 1; the 250-tick watchdog returns it to state 2.
- State 0 moves to 2 at 250 watchdog ticks without a meter frame, a state
  delta or a full state. A `11` close and an exhausted set retransmit also
  move it to 2.
- State 2 retries on the 30 ms tick while the request cannot be issued. There
  is no fixed HTTP retry count; the 128 fetch slots bound concurrent attempts.

#### Visible title state

| Condition | Title suffix |
|---|---|
| host flag 1 and watchdog below 51 ticks | ` - <rate>k` |
| host flag 0 and watchdog below 51 ticks | ` - (disconnected)` |
| watchdog at or above 51 ticks | ` - (offline)` |
| auth error `Error:UnknownUser` | ` - (no access)` |

The host flag is the block-5 subcommand 5 record in the state. The watchdog is
reset by a meter frame, a state delta, a full state and a `11` close. At the
30 ms tick, 51 ticks is 1.53 s and 250 ticks is 7.5 s.

`(offline)` is the Remote UDP data state. The host title
`RME TotalMix FX: <name> - disconnected` reports the host's audio-device link
and is independent of the Remote session.

#### Teardown

The server's UDP session entry expires after 2 s without a sent frame. The
host closes its connected socket; the client shows `(offline)` and refetches
the state at the 250-tick watchdog. This server sends `11` when it drops the
entry, so the client refetches immediately. The state session expires after
its 750-tick countdown. A device change closes the sessions; this server sends
`11`.

### 6.8 Open items

| Item | What decides it |
|---|---|
| The state-session 750-tick countdown and the live UDP delta path share the ten-session table. The reset or refresh rule for a session that stays live for more than 15 s is not decoded. | One session held for 30 s with periodic deltas, recording whether the state session is reallocated. |
| The host flag of block-5 subcommand 5 is read by the client but its server source is not decoded. | A state capture with the host device connected and disconnected. |
| Remote group editing | The Remote's Groups card displays and uses the host groups. A 2026-12-04 trace of an attempted Remote group edit sent only heartbeats; the Remote manual states groups are stored only by the host. The host UI writes membership. | None for the Remote; the host group UI is TCS's own. |

## 7. Decode status

The frame format, the command set, the set and delta sequences, the
retransmission rules, the session lifecycle, the timing and the HTTP request
surface are decoded. Open items are listed in §6.8. A TCP control session is
used only with a non-RME server; it is outside this contract.

### 7.1 Mapping reference

The state and device mappings are resolved as follows. Device writes are
defined by the UC protocol specification; the protocol carries their records
without interpreting the device operation.

| Item | Resolution |
|---|---|
| Factory names | The client draws factory names from its own table (`AN 1`, `ADAT 1`, …). The server sends empty name records. A user rename writes the four name-chunk records of §4.5.1 |
| Control Room device keys | The block-3 keys of §4.8 are the Control Room controls. The server runs the shared Control Room action; the device writes are the monitor actions in `FIREFFACE-UC-PROTOCOL-SPEC.md` §10 |
| Device settings | Preamp gain, 48 V, PAD, Inst, input and output reference levels and the `0x17` switch register are recallable TCS-state, stored in a scene's `device` section. Clock source, sample rate and pitch are not scene state |
| Channel status properties | `0x0005` on playback and output, `0x0006`, `0x000c`, `0x000d`, `0x000e`, `0x0012`, `0x0013`, `0x0014` and `0x0032` are status or static records. They are not bound to a client control and no client set for them is observed. TCS-state carries them from the seed |
| Channel Layout state | `0x0030` is the current hide state and `0x0033` is the six-layout membership mask. A layout store captures `0x0030` and sets the slot bit in `0x0033`; a layout recall writes `0x0030`. Layout state is not mixer undo |
| PFL device write | A Remote set of `0x000a` runs the shared PFL action; the device write is the matrix transition in `FIREFFACE-UC-PROTOCOL-SPEC.md` §10 |
| Solo device write | A Remote cell property-2 set with bit 6 runs the shared solo action for the cell's source in the cell's destination pair. Every other source into that pair is silenced; other pairs keep their mix. Bit 6 is serialized on the cells of the soloed pair only |
| Output strip device writes | Phase, reference level, width and Talkback receive route to the UC setters defined in `FIREFFACE-UC-PROTOCOL-SPEC.md` §10. M/S is state-only on the UC |
| Output volume and pan scope | A fader write to a linked pair writes both channels; a split pair writes one channel (§4.10) |
| Fader click | The property-2 key's destination byte is the selected submix. An output fader click selects that output's destination; the host serves the last selection as block-5 `0x0032` (§4.7.1) |
| Fader group | Fader property 2 bits 12..16 are the group mask. The moved cell's own mask selects the stored groups and the free group; members move by the same dB delta (§4.7.1) |
| Block 3 | The Control Room fields are the keys of §4.8. The remaining fields are static settings or status; the client does not bind them to controls |
| Block 5 | Snapshot, preset and layout labels, the action scalars `0x0007`, `0x0008`, `0x000a`, `0x000b`, `0x000c`, `0x000e` and `0x000f`, and the current submix scalar `0x0032`. Every label is a 32-byte slot in the eight chunks of §4.12.1. Assigning a preset rewrites the label tail, not a separate payload |
| Meter calibration | The fourth meter section carries per-channel meter trim. The client scales the two signed bytes by 0.8319467 and 0.5; byte 3 bit 0 selects the second channel half |
| Writable records | The client sends records from the state map plus the registration key. The server applies the records its setter maps; a record outside that map remains state-only |

The channel-name table, the Control Room mapping and the block 5 label tails
are device or UI details, not protocol decisions. TCS-state preserves
every record the serializer does not emit, including the channel status and
block-3 rows above.

### 7.2 Decode status

| Area | Decoded | Protocol relevant |
|---|---|---|
| Transport, ports, reply addressing | Yes | Yes |
| Handshake, registration, nonce | Yes | Yes |
| Frame header, lengths, sequences | Yes | Yes |
| Client commands `01`, `05`, `0e`; `07` is an internal retransmit type sent as `05` | Yes | Yes |
| Server commands `03`, `09`, `0b`, `11`; a retransmitted delta is `0b` with the pending sequence | Yes | Yes |
| Set/ack and delta/ack rules | Yes | Yes |
| Retransmit and session-close rules | Yes | Yes |
| Timing, tick, heartbeat and watchdog | Yes | Yes |
| HTTP requests and URL templates | Yes | Yes |
| State blob key layout and group rules | Yes | Yes |
| Fader click and current submix | Yes: the property-2 destination byte selects the submix; block-5 `0x0032` serves it | Yes |
| Fader group mask and gang law | Yes: mask bits 12..15 and 16, the moved cell's mask selects the groups | Yes |
| Channel Layout state | Yes: `0x0030` hide state and `0x0033` six-layout mask; store/recall actions `0x000f`/`0x000e` | Yes |
| Client set vocabulary | Yes: state map plus registration | Yes |
| Channel property table | Mapped controls and status records | Payload semantics, not framing |
| Block 3 field table | Control Room fields plus static settings | Payload semantics, not framing |
| Block 5 tables | Names, action scalars and the opaque bytes after each name | Payload semantics, not framing |
| Meter word and fourth-section structure | Yes; trim scale known | Payload semantics, not framing |
| Device write mapping | Defined in the UC protocol specification | No |
| TCP control session | Non-RME server only | No, outside this contract |

No undecoded area changes the frame format, the command set, the sequence
rules, the retransmission rules, the session behaviour or the timing.

### 7.3 State record coverage

A served unit emits every mapped record from its model and carries the
remaining records from its seed.

| Record family | Owner |
|---|---|
| Channel properties, names, link, reference level, EQ, dynamics | Model |
| Output faders and mixer cells for the physical outputs | Model |
| Control Room keys of §4.8 | Model |
| Solo bits of §4.6 | Model |
| Status properties of §4.5.3 | Seed or opaque client store |
| Block 3 fields | Model, factory default, seed or opaque client store |
| Block 5 names and their opaque tails | Seed, profile or opaque client store |
| Fader property 2 group bits (bits 12–16) | Model |
| Fader property 2 remaining bits and cells at destination 18 and above | Seed |

A client set to a block 3 or block 5 record the model does not interpret is
kept opaquely, autosaved and served back in the state blob. The factory block
3 defaults and block 5 name tables are served when no stored or profile
value exists.

Talkback active (`27 00 00 b0`) is the `TalkbackEnabled` monitor field. The
host reads the device talkback switch and serves the record.

## 8. Evidence

The state map and the control keys were established from captures of a
Fireface UCX with TotalMix FX and the Remote client.  The captures are kept
outside the repository.

| Capture | What it establishes |
|---|---|
| Global OSC channel sweep | every channel field, the matrix and the Control Room, one batch at a time |
| 1.96 effect sweep | every EQ and dynamics value, one pair of channels at a time |
| Client rendering probe | each EQ and dynamics property, read back in the Remote client's own EQ and dynamics panels |
| Block 5 census | table address, the 118 named slots, the name tables and the rename and assignment effects |
| Room EQ state | 63 block 3 properties and the output records `0x34`..`0x54` |
| Block 3 pass | table address, group rule, global mute and solo, speaker B link, dim, mute FX and mono |
| Direct driver | the state-sequence nonce, the host-port rule, and the set path for every channel property |
| One-action runs | the key and the state change of each control |
| Client trace | the set keys, the state deltas, the meter frames and the frame sizes |
| Client rename trace | all eight chunks of a slot in one `05` frame, ascending, chunk 7 last |
| Name commit probe | a partial sequence commits no slot; the chunk-7 write commits the whole buffer |
| Heartbeat probe | a set produces `09` immediately and `0b` only after a heartbeat |
| Snapshot recall trace | one `05` record `08 00 00 50` with the zero-based slot; block 3 `0x0000` becomes the one-based slot; the command is not stored |
| Snapshot store trace | one `05` record `07 00 00 50` with the zero-based slot; the host captures the current state into the slot |
| Layout recall trace | one `05` record `0e 00 00 50` with the zero-based layout index; Layout 5 sent 4.0 |
| Layout store trace | one `05` record `0f 00 00 d0` with the layout index; observed values 1, 2 and 5 |
| Undo trace | the client undo button sends `00 00 00 d0` with value 0.0 |
| Reset trace | Clear all submixes `0x0005`=1000; Reset channel names `0x0006`=0; Total Reset `0x0005`=5002 only |
| Preset trace | user store/recall keys and family offsets; factory apply key and channel/index encoding |
| Processor enable trace | EQ enable `0x0016` and Dynamics enable `0x0025` with value 1.0 |
| Offline model states | block 3 defaults, 1012-default and 1027-workspace block 5 counts, and the Room EQ range on UFX III and UCX II |
| Restore | snapshot 1 after each run |

The sweep covered every channel field for all 18 channels of each channel
type, every matrix cell and the Control Room.  Phantom power, loopback,
snapshot load and layout load were outside its scope.

The Global OSC meter feedback addressed to the OSC controller is not the
Remote UDP channel and is not part of this contract.

A capture writes every frame with an epoch timestamp and the first 4096 bytes
of payload, so a state delta fits in one record.  The frames are decoded
offline; the client is never modified.
