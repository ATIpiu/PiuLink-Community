# Windows client RTSP request construction

Rust constructs the method, target, ordered headers, sequence, and body attachment for OPTIONS, DESCRIBE, SETUP, ANNOUNCE, and PLAY. It lends a native-compatible request for the synchronous exchange. The option nodes and numeric header strings live on the stack. Requests keep their existing ordering, header spelling, and RTSP/1.0 framing. The native SDP generator still supplies the ANNOUNCE body, and Rust releases it after the exchange or rejects and releases an invalid body before transport.

```powershell
# Run from an x64 MSVC developer command prompt.
python verify.py --source $pinnedQt --cargo $cargo --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 162 cases against the pinned Moonlight C request builder and serializer. The comparison checks every serialized byte, the header/body split on legacy ENet, the response body expectation, the final CSeq, and SDP cleanup. Cases cover five server versions, TCP and ENet formatting, SETUP with and without a session, binary and empty ANNOUNCE bodies, transport rejection, and SDP generation failure. Four explicit checks exercise missing session tokens, a negative SDP size, and sequence exhaustion. The separate handshake audit passed all 267 replays and seven rejection or cleanup checks with the updated binding seam.

The `6.1.0-piulink.30` Windows receiver used the original pairing with an isolated Rust Host. After one deliberate 461 response, three new sessions opened the desktop with H.264, HEVC, and AV1 at 1280×720 and a 60 FPS request. Each window displayed four matching black and white transitions. The three sessions rendered 59.4, 59.4, and 60.0 FPS and disconnected cleanly. This run used modern encrypted TCP. The legacy ENet request format was exercised in replay.
