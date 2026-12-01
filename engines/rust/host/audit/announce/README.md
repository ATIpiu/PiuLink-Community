# RTSP ANNOUNCE and audio bandwidth

The standalone Windows Host uses the announcement parser and video bandwidth calculation originally shipped in the PiuLink Sunshine DLL. The stereo quality indication from the RTSP Host header takes precedence over the SDP quality field. The same decision sets the actual Opus encoder to 96 or 512 kbps. A configured session bandwidth reserves room for audio, FEC and transport overhead. With no configured bandwidth the negotiated maximum is used unchanged.

The native driver links the shipped DLL, uses the original stereo Host-header condition from `rtsp.cpp`, and reads all six encoder bitrates from the original `audio.cpp`. The Rust driver uses the production Host modules. The 96 cases cover absent and explicit bandwidth, malformed and missing fields, quality flags and headers, client refresh rate and first-occurrence precedence. Surround uses the SDP quality flag and the negotiated channel count to reserve video bandwidth. The 36 additional cases cover six and eight channels with both quality settings and different Host headers. See [speaker mapping and decoded audio](../surround/README.md).

```text
python verify.py --source PATCHED_SUNSHINE --shipping-dll PIULINK_NVENC_RATE.DLL --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

## H.264 reference pictures on Windows

In 0.2.185.31 the Host parsed the reference-frame limit but left NVENC's per-picture prediction count and DPB size at their defaults. This machine produced an H.264 SPS allowing three reference pictures. The paired Windows receiver negotiated one and rewrote its SPS accordingly. Starting with 0.2.185.32 the Host passes one prediction reference to NVENC and supplies the client's nonzero DPB limit. A zero limit allows the driver to select the buffer size. The software encoders receive the client's nonzero reference limit directly.

Run on an interactive Windows desktop with NVENC, Cargo and the packaged FFmpeg. The two RustAnything cases compare the shipped DLL's reference plan to `max_num_ref_frames` in H.264 produced by the Host's WGC capture and encoder. The hardware test also checks `max_dec_frame_buffering` at both one and three. The cases require GPU support for multiple references.

```text
python reference_buffers.py --shipping-dll PIULINK_NVENC_RATE.DLL --rust-anything RUST-ANYTHING.EXE --ffmpeg FFMPEG.EXE --output SCRATCH
```

The installed H.264 Windows receiver used its existing pairing on the ordinary Host ports and a one-time device access grant. Each trial switched 720p → 1080p → 720p, then showed eight successive patterns of 35 gray tiles on the Host. Each receiving-window sample used the median of the central 5×5 pixels in a tile, after holding the pattern for 320 ms. An error greater than 22 on the 8-bit grayscale counted as a mismatch.

| Measurement | Suite 0.2.185.31 | Suite 0.2.185.32 |
| --- | ---: | ---: |
| Mismatching tile samples | 145/280 | 0/280 |
| Largest grayscale error | 191 | 2 |
| Receiver log messages containing `Missing reference picture` | 397 | 0 |

The same Client 0.2.72 and the same desktop and scripts were used for both runs. These measurements cover this H.264 hardware-decoding case.

On the same installed suite 0.2.185.32, the original M367FC card reached a rendered desktop over Ethernet/Wi-Fi in 1.068 seconds and reconnected in 0.926 seconds. The tablet kept one session through 4K → 1080p → 4K and frame-rate changes. With AV1 NVENC, 420 center samples across twelve changing gray-tile patterns matched the source. The 4K 30/60 FPS motion trials measured 29.47/58.39 actual presentations per second over approximately 15.5 seconds each. The 95th-percentile frame intervals were 50.01/24.99 ms. These were controlled desktop measurements; extended game sessions and other display modes still require coverage.

## ANNOUNCE rejection and retry

A malformed announcement returns RTSP 400. An offer missing mandatory media
encryption returns 403. The standalone Rust Host also requires encrypted
control and keeps 461 for unsupported codec or launch-mode proposals.
RustAnything compared the two shared rejection branches from the pinned
Sunshine handler.

The authenticated RTSP integration test sends a valid offer, then malformed
SDP and an under-encrypted offer. It confirms 400 and 403 and verifies that
PLAY returns 455 after the rejected proposal. The same connection then
accepts valid ANNOUNCE and PLAY. The normal .46 receiver used its original
pairing to negotiate and render HEVC 720p60 at 60.0 FPS with both stereo
markers.

## Negotiated Opus frame duration

At Sunshine revision `14ffa6f`, `cmd_announce` reads
`x-nv-aqos.packetDuration` (default 5 ms). Both the capture and encode
loops use the negotiated duration times the 48 kHz sample rate. Earlier
Rust Host builds rejected 20, 40 and 60 ms in the RTSP mode check even
though the audio worker could capture, encode and send those frames.
The mode check now calls the audio worker's duration validator.

The encrypted TCP regression in
`negotiated_rtsp_session_reports_capabilities_and_recovers_from_a_rejected_offer`
sends 20 ms (200), 30 ms (461), then PLAY (455). The same authenticated
transport accepts 40 ms (200), 60 ms (200) and PLAY (200) on retry. The
normal Windows Qt offer chooses 5 or 10 ms. Its 10 ms playback, the
separate real-codec tests of five durations, and the two-viewer
failure-isolation trial are recorded in the
[audio worker audit](../opus-encode-error/README.md).

## Completed sessions and reconnect

The Rust Host removes completed media sessions from the registry after
transport and display teardown. Status and launch also discard a completed
entry if they observe it before the worker removes it. Pending sessions
remain visible. Removal uses the identity of the completed worker, so late
cleanup cannot remove a new session from the same paired device.

RustAnything matched both running and stopping states from the pinned
Sunshine cleanup function. Eleven session tests passed, including cleanup,
pending state and a late old worker. Two successive streams with the
original Windows pairing each rendered 60.1 FPS with stereo markers from
the secondary SDR output. Disconnecting after each run restored that
output and returned the Host to idle.
