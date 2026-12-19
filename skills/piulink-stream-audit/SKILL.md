---
name: piulink-stream-audit
description: End-to-end streaming & P2P dataflow chain code review methodology for PiuLink across Windows, macOS, Linux, Android, iOS, and HarmonyOS. Use when auditing PiuLink streaming latency, packet loss/GOP stalls, P2P hole-punching, clock drift, display/VDD recovery, or Win32/FFI concurrency bugs.
---

# PiuLink End-to-End Streaming Chain Audit Skill

Use this skill to audit PiuLink's pure-Rust cross-platform streaming, P2P tunnel, display topology, and peripheral control source code by tracing **complete end-to-end dataflow and state-machine chains** rather than reviewing files in isolation.

## 1. Six Canonical End-to-End Chains

Always partition full-codebase audits into these six end-to-end chains (suitable for parallel multi-agent review):

1. **Chain 1 — Host Capture → Color/HDR → Encode → Packetize/Send → Rate Control & IDR Recovery**
   - `engines/rust/host/src/{media/**, dxgi_sdr/**, codec.rs, capture_queue.rs, shared_capture.rs, media_udp.rs, network_send.rs, audio*.rs, wasapi.rs, portable_*.rs, platform/linux.rs, secure_capture_*.rs}`
   - `engines/rust/integration/macos-host/src/{video.rs, audio.rs, control.rs, session/**}` & `Capture.swift`
   - `apps/linux-host/rust-host/src/internal_media.rs`
2. **Chain 2 — Wire Transport → RTP/FEC Reassembly → PLI/RFI Feedback → Decode Queue → Frame Pacing & Render**
   - `engines/rust/integration/wire/{video_*.rs, fec.rs, loss.rs, recovery.rs, display_queue.rs, audio_*.rs}`
   - `engines/rust/client-engine/src/{receive.rs, audio.rs, live_bitrate.rs, session/**}`
   - `engines/rust/integration/{windows-player, macos-player, linux-player}/**`
3. **Chain 3 — Mobile Streaming Chain (Android JNI/Java + iOS ObjC/Rust + HarmonyOS ArkTS/NAPI)**
   - `engines/rust/integration/{wire/android_*.rs, android-core/src/**}`, `piulink-android/app/src/main/java/com/limelight/**`
   - `apps/ios-client/{PLStreamEngine.m, PLRightDock.m, PLVirtualWasd.m, prepare.py, *.patch}`, `engines/rust/apple-app/src/**`
   - `apps/harmony-client/{parity-overlay/**, native-overlay/**, *.ets, *.patch}`
4. **Chain 4 — P2P Direct Tunnel, Invite Clock Anchoring, NIC Selection & NAT Traversal**
   - `engines/rust/tunnel/src/**`, `services/rendezvous/*.go`
   - `crates/piulink-host-core/src/{direct_invite.rs, diagnostics.rs}`, `apps/{windows-client, linux-host, linux-client}/**`
5. **Chain 5 — Display Topology, Virtual Display (VDD / Super Screen), Audio Route & Crash Recovery**
   - `crates/piulink-host-core/src/{display_topology/**, recovery.rs, virtual_devices/**, companion/http*.rs}`
   - `engines/rust/host/src/{display*.rs, owned_vdd_*.rs, audio_route/**, nvprefs/**, app/host.rs, app/runtime.rs, session/launch.rs}`
   - `engines/rust/integration/macos-host/src/{displays.rs, display_modes.rs, virtual_displays.rs}`, `apps/linux-host/rust-host/src/display.rs`
6. **Chain 6 — Control Channel, Input/Gamepad/Clipboard/Mic/File-Transfer & UI Thread Lifecycle**
   - `engines/rust/host/src/{control_transport/**, input*.rs, gamepad*.rs, key_*.rs}`
   - `engines/rust/integration/windows-player/src/{pads.rs, input.rs, ipc.rs, window/**}`
   - `apps/windows-client/**`, `apps/windows-host/**`, `crates/piulink-host-core/src/{clipboard.rs, microphone.rs, file_transfer/**}`, `assist/**`

## 2. Seven Mandatory Audit Invariants (PiuLink Failure Taxonomy)

At every stage boundary along a chain, verify:

1. **Queue Capacity, Backpressure & P2P Burst GOP Survival**:
   - Can a 3–8 frame P2P burst overflow a `sync_channel` (`try_send` with `retry_limit = 0`), evict an incomplete FEC-recoverable frame from a 2-slot reassembly window, or call `resetFrames()` wiping already-buffered frames?
   - Does encrypted RS(6,4) audio FEC strip zero-padding blocks before AES-128-CBC PKCS#7 decryption on variable-length Opus packets? Are playback audio buffers bounded (e.g. ~80–120ms, never unbounded `u32::MAX` 4 MB PulseAudio buffers or tiny 4ms `burst * 2` AAudio buffers)?
2. **Backend / Platform Asymmetry & IDR Respawn Storms**:
   - Distinguish native hardware encoders (NVENC/AMF/VideoToolbox) from FFmpeg/GStreamer subprocess encoders (QSV/VA-API/Software): never advertise live-bitrate `bit 1` on restart-only encoders, preserve remote-cursor `bit 4`, reply negative ACK `(op, 0)` on unsupported `PIULINK_EXT` ops, enforce short GOPs (`0.5s`–`2s`) + process-restart cooldowns, and ensure VideoToolbox/MediaCodec callback decode errors propagate immediately to PLI/IDR recovery.
   - Verify helper process teardown (`BrokeredProcess`, `piulink-capture-prewarm`) is serialized before reopening single-owner `IDXGIOutputDuplication`.
3. **Clock Skew Anchoring & Monotonic Timelines**:
   - Cross-machine timestamps (P2P `v2/open` offers, leases, tokens) MUST anchor to the rendezvous server HTTP `Date` header (with HTTP 400 clock-skew retry) rather than raw local `SystemTime::now()`.
   - Intra-machine RTP PTS, frame pacing, timeouts, and audio deadlines MUST use monotonic `Instant` (cumulative deadlines, never per-iteration relative sleep or pure `frame_count / target_fps` synthetic PTS) and wraparound-safe modular arithmetic (`wrapping_sub` with half-space check).
4. **Physical NIC Filtering, Route Metric & Transient UDP Resilience**:
   - All NIC enumerators (tunnel, Host `v1/publish`, QR `local_hints`, LAN sweep) must filter out `IF_TYPE_TUNNEL`, VPNs (`utun*`, `wg*`, `tun*`, Wintun, TAP, Radmin, EasyTier), virtual bridges (`docker*`, `br-*`, `virbr*`, `veth*`, Hyper-V, WSL, VMware, VirtualBox, `bridge*`, `vmenet*`, `awdl*`), and Bluetooth PAN, ranking gateway-bearing wired Ethernet (`eth*`/`en*`) ahead of Wi-Fi and cellular by OS route metric.
   - Every UDP socket on Windows must disable `SIO_UDP_CONNRESET` (`10054`) and every UDP send/recv loop (video, audio, punch, UPnP SSDP, forwarder) must treat transient ICMP/buffer errors (`WSAECONNRESET`, `ECONNREFUSED`, `ENOBUFS`, `WouldBlock`, `EINTR`) as single-datagram drops rather than fatal session/tunnel errors.
5. **Restore Idempotency (`all_ok` vs `any_changed`) & Baseline Integrity**:
   - Restore functions must return `true` (`all_ok`) when target state is already reached to avoid infinite 15s repair loops.
   - Never delete or fault-archive display/HDR/mode recovery journals while waiting for an asleep/unplugged/KVM-switched physical monitor or while virtual-only (`MttVDD`) is still active; never overwrite a recovery baseline when `physical_displays.is_empty()`; serialize `/v1/displays/select` under `session_displays_lock`; and never re-enable a disabled `MttVDD` at idle boot due to a stale marker file.
6. **UI Thread, Win32 Re-entrancy, COM & FFI Memory Safety**:
   - Never hold `&mut State` from `GWLP_USERDATA` across synchronous `SendMessageW` / modal Win32 loops; use `SWP_ASYNCWINDOWPOS` for cross-process `SetWindowPos`; bound `GlobalLock` reads with `GlobalSize`; declare RAII `ComInit` as the *last* struct field so COM interfaces `Release()` before `CoUninitialize()`; run blocking P2P/HTTP/lock-file I/O off UI threads.
7. **Focus-Loss, Tray-Exit & Cross-Component State Sync**:
   - On window focus loss (`Alt+Tab`, `Cmd+Tab`, mobile overlay/app-switcher), release held keyboard/virtual-WASD keys, mouse buttons, and gamepad vibration *without* sending `mask = 0` ViGEm controller unplug events; route tray exit through `WM_CLOSE` so active display leases and child processes tear down gracefully; keep in-stream toggles (`F11` fullscreen, Super Screen orientation capability checks) synced with persistent client config.
