# IDR requests and reference invalidation

RustAnything 5.0.2 recorded and replayed 26 callback inputs on Windows on 2026-11-29. All 26 matched, with zero skipped. The C++ probe compiles the packet type table and the two unmodified callback registrations extracted from the patched Sunshine `src/stream.cpp`. It observes the event and signed frame numbers delivered to the mailboxes. The Rust probe imports the decoder used by the Host.

```text
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The Host authenticates control records and checks sequence numbers before dispatch. Invalidating references through the external FFmpeg encoder requests a new IDR, following the Sunshine avcodec fallback. The original direct NVENC selective reference invalidation path remains open. A Rust test separately exercises a damaged authentication tag, replay, and a short invalidation payload. The C++ probe receives complete frame ranges only.

The opt-in Windows capture test starts an encoder on a physical desktop, requests a refresh twice, verifies both coalesce, and checks for an IDR followed by an inter frame from the replacement encoder. The full Host test run including this hardware case passed 23/23.

An installed Windows client using its original pinned identity streamed a 3840×2160 source from the gated candidate over loopback at 1280×720/30 AVC. With the original WGC default crop the visible receiver pixel failed all four transitions. With aspect-preserving scaling the same test observed RGB 000000, FFFFFF, 030002 (within tolerance), FFFFFF. F15, both stereo channel markers and return to idle passed. This session did not measure the physical tablet's image, trigger native NVENC selective invalidation, or exercise an installer.
