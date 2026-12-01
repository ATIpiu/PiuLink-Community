# Windows client RTSP TCP exchange

The Windows receiver uses Rust for connection retry, MTU-sized sends, receive polling, response assembly, and cleanup. The adapter calls the existing Windows socket functions and passes the complete response to the existing RTSP record and parser entry points. TCP keeps the same retry and receive deadlines and the legacy EOF boundary. The legacy ENet path continues to use its separate implementation.

```powershell
# Run from an x64 MSVC developer command prompt.
python verify.py --source $pinnedQt --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 32 cases against the pinned Moonlight C transaction and send loop. Both drivers compare return flags, Winsock errors, request and reply checksums, connect and retry actions, receive calls, local address capture, and socket close. The cases cover fragmented replies, valid replies through 1 MiB, connection refused and exhausted retries, interrupted retries, serialization failure, send and receive failures, receive timeouts, and parser rejection.

Three explicit differences have separate assertions. A short write resumes at the first unsent byte. A zero-byte write ends the exchange with `WSAECONNRESET`. A response over 1 MiB closes the socket without forwarding the payload to the record parser.

With its existing Windows pairing, the 6.1.0-piulink.26 build connected to an isolated Rust Host. The Host returned 461 to the first encrypted ANNOUNCE. The receiver cleaned up its audio and platform state without starting video, and the Host returned to idle. Two later sessions on the same pairing rendered HEVC at 59.5 and 59.6 FPS. The first displayed four matching black and white transitions on the Windows receiver and both disconnected cleanly. The 6.1.0-piulink.25 control run showed the same rejection and recovery sequence. The isolated Host closed after testing.
