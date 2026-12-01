# Windows frame feedback verification

The Windows receiver and Android share the Rust sender policy for periodic
feedback and recovery requests. Rust drains pending Sunshine FEC reports before
the reliable 100 ms ping, constructs the 50 ms legacy loss report, and encodes
explicit IDR or reference-invalidation requests. The native adapter provides
the latest frame IDs and sends on the existing connection. The last two bytes
of the eight-byte ping are now initialized to zero.

```powershell
# Run from an x64 MSVC developer prompt after building the engine.
python verify.py --source $pinnedQt --stage $piulinkCore --rust-anything $rustAnything --output $output
```

RustAnything compared 134 traces against the pinned Moonlight C functions and
original ByteBuffer implementation. The replay compares written packet bytes,
channel, reliability, FEC batching, stop and failure callbacks, sleep intervals,
and IDR and invalidation ranges. It checks the two previously unwritten ping
bytes separately in the candidate.

Two original-pairing connections from the .54 release receiver to an isolated
Rust Host rendered HEVC 720p60 at 60.1 and 60.0 FPS and decoded both stereo
markers. The secure Host also declined launch without a display lease and
returned to idle after each disconnect.

In an isolated repeat with whole-frame omissions the receiver logged 29 IDR
requests and 134 reference-invalidation requests. The Host confirmed the
requested encoder cut from 4,668 to 2,334 kbps. After full delivery resumed,
the receiver reached 59.761 FPS and the Host restored its audio route and
process priority. The legacy loss-report path was exercised in replay.
