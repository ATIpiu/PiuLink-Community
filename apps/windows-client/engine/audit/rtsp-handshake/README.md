# Windows client RTSP handshake

Rust selects the transport and client protocol generation, chooses when to prefer the Host's session URL, and schedules OPTIONS, DESCRIBE, audio/video/control SETUP, ANNOUNCE, and the appropriate PLAY sequence. The same Rust function selects the negotiated video profile from the advertised SDP and both endpoints' codec masks. The native adapter marshals requests, applies the existing metadata and port effects, releases parsed responses, and carries out the ENet calls for legacy servers.

```powershell
# Run from an x64 MSVC developer command prompt.
python verify.py --source $pinnedQt --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 267 distinct inputs using the original pinned C handshake and the generated Windows adapter. The outputs compare request order, targets, session propagation, transport lifecycle, URL and version policy, codec selection, ports, and failure results. Transport calls and response data are controlled for the replay. Seven additional assertions cover releasing responses after failure, rejecting a missing SDP body or empty session token, and rejecting zero results on failed exchanges.

The installed Windows pairing connected to an isolated Rust Host using receiver build `6.1.0-piulink.28`. The first encrypted ANNOUNCE received a deliberate 461 rejection. The receiver cleaned up before starting video and the Host returned to idle. Three subsequent sessions used H.264, HEVC, and AV1 at 1280×720 with a 60 FPS request. Each receiver window displayed four matching black and white transitions. The three sessions rendered at 60.0, 59.9, and 59.9 FPS and disconnected cleanly. Legacy server variants were exercised in the replay harness.
