# TotalMix Remote installer cabinet proxy

Builds a small x86-64 `Cabinet.dll` that implements the Windows Compression
API functions the RME TotalMix Remote 2.0 installer imports by ordinal:

| Ordinal | Function |
|---|---|
| 40 | `CreateDecompressor` |
| 43 | `Decompress` |
| 45 | `CloseDecompressor` |

The installer uses `COMPRESSION_FORMAT_XPRESS_HUFF` (4). Wine's built-in
`Cabinet.dll` forwards the call to `ntdll`, which does not implement format 4,
so the installer exits. The proxy supplies the decoder; the installer keeps
parsing its own container.

Build:

```sh
make
```

Run the installer through `scripts/tm-remote-install.sh`. It places the proxy
in the prefix's `system32`, runs the official installer with
`WINEDLLOVERRIDES=Cabinet=n`, restores the original DLL and verifies the
installed client.

The decoder is our implementation of the XPRESS Huffman format (MS-XCA). No
RME or Microsoft binary is shipped.
