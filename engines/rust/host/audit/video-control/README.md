# IDR requests and reference invalidation

RustAnything 5.0.2 recorded and replayed 26 callback inputs on Windows on 2026-11-29. All 26 matched, with zero skipped. The C++ probe compiles the packet type table and the two unmodified callback registrations extracted from the patched Sunshine `src/stream.cpp`. It observes the event and signed frame numbers delivered to the mailboxes. The Rust probe imports the decoder used by the Host.

```text
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The Host authenticates control records and checks sequence numbers before dispatch. Invalidating references through the external FFmpeg encoder requests a new IDR, following the Sunshine avcodec fallback. The direct NVENC path was verified subsequently in suite .37 (below). A Rust test separately exercises a damaged authentication tag, replay, and a short invalidation payload. The C++ probe receives complete frame ranges only.

The opt-in Windows capture test starts an encoder on a physical desktop, requests a refresh twice, verifies both coalesce, and checks for an IDR followed by an inter frame from the replacement encoder. The full Host test run including this hardware case passed 23/23.

An installed Windows client using its original pinned identity streamed a 3840×2160 source from the gated candidate over loopback at 1280×720/30 AVC. With the original WGC default crop the visible receiver pixel failed all four transitions. With aspect-preserving scaling the same test observed RGB 000000, FFFFFF, 030002 (within tolerance), FFFFFF. F15, both stereo channel markers and return to idle passed. This session did not measure the physical tablet's image, trigger native NVENC selective invalidation, or exercise an installer.

## Native NVENC reference recovery, suite .37

Sunshine passes the lost frame range and the last submitted NVENC timestamp to the original DLL. RustAnything 5.0.2 recorded 48 trajectories from that DLL, comparing callback arguments, retries, duplicate suppression and pending confirmations. All 48 replayed against the shared Rust range policy. The standalone Host translates the receiver’s wire frame numbers to the active helper's timestamps. Replacement encoders restart their timestamps while the stream keeps counting. Requests crossing that boundary or preceding the most recent keyframe take the IDR path. A unit test covers skipped and unsent pictures. The driver is queried for multi-reference and invalidation caps for each codec. The RTSP capability probe performs a small offscreen invalidation.

[reference_loss.py](../native-nvenc/reference_loss.py) also exercises the release encoder with a changing NV12 surface. H.264, HEVC and AV1 each ran with a one-picture buffer, automatic depth, and a four-picture buffer. Pictures 9 and 10 were removed before decoding. In all nine runs the next twelve decoded pictures matched the intact stream by frame hash. The six multi-reference runs recovered on the first inter picture; the other three used IDR. Each included a subsequent expired-range and future-range fallback.

The installed Windows receiver used its existing pairing with an isolated loopback Host built by [impaired_host.py](../native-nvenc/impaired_host.py). The QA sender omitted every encrypted data and parity shard of frame 128, then all nine frames 233 through 241. The normal HEVC and AV1 receiver requested invalidation, received an RFI-marked inter picture at frame 130, and received an IDR at frame 243 for the longer loss. H.264 negotiated one reference and requested IDRs, delivered at frames 130 and 243. All three sessions displayed two newly changed desktop colors after each loss and disconnected to idle. The installable Host contains the normal sender.

With the native helper removed from a separate isolated runtime, the installed receiver also resumed visible H.264 desktop updates after both losses using the compatibility encoder and IDR fallback.

The normal suite upgrade on ATIPIU-5090 installed 0.2.185.37 (Host 0.2.214, Client 0.2.72). The Host kept its original identity and seven pairings. The Rust service ran with the old Sunshine service and executable absent. The original paired Windows client streamed HEVC from the installed Host over Ethernet and switched from 1280×720/30 to 1920×1080/60 and back on one lease. All 280 tile centers were within one grayscale level.

The original M367FC LAN card rendered the installed Host's 4K60 AV1 desktop in 1.231 s and reconnected in 1.115 s. During a continuous pan of Windows' bundled Spotlight photo, the tablet's presentation layer recorded 5,364 frames over 91.19 s. Mean rate was 58.81 fps, P95 interval 25.01 ms, P99 33.32 ms, and maximum 50.09 ms. Three held photo positions each provided 2,108 luma samples from the tablet screenshot compared with the source image. Bright regions had a median signed offset of +1 level at each position; the whole-image P95 absolute differences were 10, 10 and 9 levels. A separate grayscale tile run matched all 420 centers exactly. These measurements cover SDR pixel values and tablet presentation intervals. Physical panel brightness, HDR transfer and loss on the actual Wi-Fi route still require separate evidence.
