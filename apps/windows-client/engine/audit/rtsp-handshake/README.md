# Windows client RTSP handshake

Rust selects the transport and client protocol generation, chooses when to prefer the Host's session URL, and schedules OPTIONS, DESCRIBE, audio/video/control SETUP, ANNOUNCE, and the appropriate PLAY sequence. Rust reads the DESCRIBE codec markers, reference frame invalidation, feature flags and encryption flags. It also parses the SETUP ports, ping payloads, control connect data and session ID. The native adapter publishes those values to the media streams, notifies audio when its port is ready, releases parsed responses, and carries out the ENet calls for legacy servers.

```powershell
# Run from an x64 MSVC developer command prompt.
python verify.py --source $pinnedQt --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 319 distinct inputs using the original pinned C handshake and its SDP and transport parsers, against the generated Windows adapter linked to Rust. The outputs compare request order, targets, session propagation, transport lifecycle, URL and version policy, codec selection, ports, feature and encryption flags, ping payloads, connect data and failure results. The replay supplies mock transport responses and covers missing fields, port range limits, malformed numbers, and Windows signed and unsigned prefix conversion. Seven additional assertions cover releasing responses after failure, rejecting a missing SDP body or empty session token, and rejecting zero results on failed exchanges.

The installed Windows pairing connected to an isolated Rust Host using receiver build `6.1.0-piulink.28`. The first encrypted ANNOUNCE received a deliberate 461 rejection. The receiver cleaned up before starting video and the Host returned to idle. Three subsequent sessions used H.264, HEVC, and AV1 at 1280×720 with a 60 FPS request. Each receiver window displayed four matching black and white transitions. The three sessions rendered at 60.0, 59.9, and 59.9 FPS and disconnected cleanly. Legacy server variants were exercised in the replay harness.

The normally deployed `6.1.0-piulink.56` receiver exported both new
Rust metadata entry points. It played three 1440p HEVC sessions against
an isolated Host using the existing Windows pairing. Separate AV1
and H.264 viewers connected concurrently. Both rendered 60.1 fps,
received audio and disconnected normally. Audio continued on the second
viewer after the first left. The new parser's legacy SETUP and malformed
reply cases were exercised by the pinned-source replay.
