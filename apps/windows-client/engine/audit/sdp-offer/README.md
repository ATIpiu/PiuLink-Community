# Windows client RTSP ANNOUNCE SDP

Windows receiver 6.1.0-piulink.31 uses Rust to build the ANNOUNCE SDP offer. The existing C entry point formats the numeric address and passes the negotiated codec, decoder capabilities, ports, bitrate, display and audio settings to Rust. It uses the caller's allocator for the returned SDP. Packet size, encryption flags, Opus packet duration and surround mode are committed after the complete payload has been allocated.

From an x64 MSVC developer prompt, run against the pinned Moonlight Qt checkout:

```powershell
python apps/windows-client/engine/audit/sdp-offer/verify.py --source <moonlight-qt> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
```

RustAnything recorded 315 invocations of the pinned C generator and replayed the same inputs through the Rust generator and production C adapter. All payload bytes, lengths, warnings and negotiation side effects matched. The matrix covers four legacy GameStream generations, version thresholds for modern GFE, Sunshine flags, IPv4 and IPv6, LAN and remote bitrate, HDR/color and YUV444 flags, slices and reference frames, encryption, and stereo, 5.1 and 7.1 surround. Three fault checks rejected an undersized encrypted packet, an unaligned packet and an allocation failure while preserving caller state. The portable Rust crate passed all 30 unit tests.

The existing Windows pairing first encountered a controlled ANNOUNCE 461 rejection against an isolated Rust Host. The receiver unwound without starting video. Subsequent H.264, HEVC and AV1 sessions reached the Windows renderer, each with four verified pixel changes and a clean Host return to idle. Rendered rates were 59.9, 60.0 and 59.3 FPS at 720p60. The [first-frame timings](../first-frame/README.md) use separate HEVC trials on the same machine. Legacy GFE results are from replay. This build was exercised as a separate receiver.

Four additional HEVC desktop sessions negotiated 5.1 Opus at 256 and 1,536 kbps and 7.1 Opus at 450 and 2,048 kbps. The SDL output contained the expected left and right test tones in all four modes. The Host returned to idle after every session.
