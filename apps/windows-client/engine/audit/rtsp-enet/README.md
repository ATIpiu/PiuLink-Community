# Windows client legacy RTSP exchange

Rust queues and flushes the request header and optional body as separate reliable channel-0 packets. It waits for the response header and any expected body, assembles them for the RTSP parser, and releases received packets and failed sends. The Windows adapter calls the bundled ENet library for packet I/O and keeps the existing failure diagnostics. Serialization uses a header-only copy, so the request keeps its payload throughout the exchange.

```powershell
# Run from an x64 MSVC developer command prompt.
python verify.py --source $pinnedQt --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir --enet-lib $builtMoonlightCommonLib
```

RustAnything replayed 30 cases against the original pinned C exchange. The comparison checks packet lengths and checksums, reliable sends and flushes, per-reply waits, parser input, failures, and packet release. Three extra assertions check that an assembled response over 1 MiB is rejected and that an encrypted session cannot send a plaintext request over the legacy transport.

Both implementations were also exercised over real Windows IPv4 and IPv6 loopback UDP sockets with the pinned ENet fork. On each family, a header-only exchange and an exchange with separate request and reply bodies succeeded. Both bodies exceeded the negotiated ENet MTU and arrived intact. When the server sent only a header and disconnected, the client returned failure without invoking the parser. A fresh exchange immediately succeeded. This harness tests the legacy transport boundary with a local peer.

The `6.1.0-piulink.29` Windows receiver also ran the encrypted TCP path against an isolated Rust Host using the original Windows pairing. After a deliberate 461 response, the next two HEVC sessions displayed four matching black and white transitions each and rendered at 59.7 and 59.9 FPS. Both disconnected cleanly. A physical legacy GameStream Host remains outside this test.
