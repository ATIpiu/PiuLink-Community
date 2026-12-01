# Windows suite 0.2.185.51 candidate

The local Windows x64 development suite was built from `e1df1a5`. The detached build worktree assigned Host 0.2.228 and reused Client 0.2.75 with Qt receiver 6.1.0-piulink.31. The public-preview build profile uses the existing microphone installation. The outer EXE is unsigned.

```text
PiuLink-Windows-0.2.185.51-win-x64.exe
SHA-256 81a8e5cfd4f2d488f422fc1cca29ce60826701939efabbdcaded03d3936ed687
```

Offline verification passed for the attached Host and Client payloads, Rust service registration, migration guard, and persistent identity rules. The ViGEmBus installer signature and the staged ShareTarget MSIX signature were valid. The extracted Host assembly retained the production activation endpoint. The build includes the [NVIDIA global settings transaction](nvprefs/README.md#全局-openglvulkan-生命周期) and the [Rust ViGEmBus installation endpoint](vigembus-install/README.md).

The extracted Host passed isolated HTTPS tests for CSRF, read-only management and driver metadata. Missing and invalid ViGEmBus packages were rejected by the installation endpoint. The test used an isolated fixture and did not launch an elevated installer.

## Playback using the existing Windows pairing

Both endpoints ran from the extracted bundle. A private fixture reused the existing paired credential and Host identity. A launch without a prepared display lease returned HTTP 403 and left the engine idle. With a valid lease, diagnostics recorded RTSP start, negotiation acceptance, the first video frame and media session end. The receiver displayed the desktop test pattern at 1.934 seconds from process startup, measured 60.2 rendered frames per second and matched two subsequent shade changes.

The separate 720p60 SDR run displayed the fixture at 2.045 seconds and measured 60.0 rendered frames per second. The medians for all 56 sample groups matched the expected values across eight gray levels. The two sessions were loopback tests on one Windows machine. qWAVE returned Windows error 1168 for the loopback control, video and audio flows, so these runs provide no physical-network QoS evidence.

## Installed upgrade and reboot

The read-only baseline for an upgrade from installed suite 0.2.185.46 to candidate 0.2.185.51 recorded eight existing pairings and bound the check to the extracted binaries. The installed Rust streaming service was running and automatic. No Sunshine service was registered. The installed upgrade and subsequent functional checks are recorded below.

## Functional follow-up with Windows and the physical tablet

The extracted 0.2.185.51 Host and Windows Client completed three local sessions with the retained pairing, including a disconnect and reconnect. First visible desktop frames arrived in 2.299, 1.919 and 2.406 seconds from receiver process startup. Rendered rates were 60.2, 60.0 and 60.3 FPS. The SDR chart run verified all 56 transitions. A launch without a prepared display lease returned 403 and left the Host idle. The RTSP and media diagnostics recorded normal session cleanup.

At the same source revision, the Windows Rust Host suite passed 105 tests with 20 ignored in the default run. A separate integration suite passed 45 tests with two ignored. A targeted run of 14 NVIDIA tests included disposable driver profile fixtures. RustAnything 5.0.2 replayed seven service stop decisions and 27 NVIDIA profile decisions against the pinned original. Service stop, wait deadlines and fallback were simulated in the replay. The installed service did not stop during this follow-up.

The M367FC ran Android 0.3.314 (version code 334) and used its existing paired card over Wi-Fi to the installed 0.2.185.46 Rust Host. Five connections presented the desktop, with first frames in 1.142–1.882 seconds from the tap. The final 4K HDR grayscale check preserved all eight steps in both directions across four strips, with at most one code of within-patch P95–P5 spread. Two earlier checks sampled while the tablet's trust notification covered the bottom strip. A cropped capture identified the notification, and the repeat sampled after it cleared.

The AV1 Main 10 WGC HDR moving-photo session presented 852 frames over 14.24 seconds at 59.75 FPS. Presentation interval P95 was 25.01 ms and the maximum was 49.99 ms. A separate session sent four Android stylus events into the Windows chart with a maximum pointer position error of one pixel. The installed Host returned to zero streams and no running app. The tablet results cover the installed baseline. The candidate still needs tablet playback after an actual upgrade and reboot.

## Installed upgrade and functional acceptance

The user ran the suite installer. The installed system upgraded from 0.2.185.46 to 0.2.185.51, Host 0.2.228 and Client 0.2.75. The post-install verifier matched the four streaming binaries to the candidate payload. All eight pairings, the original Host identity, configuration and application catalog, and the saved Windows client identity and Hosts matched the baseline. The automatic Rust service was running with one child worker. No Sunshine service or legacy engine executable was present.

The installed Windows CLI and receiver used the retained pairing for two 720p60 HEVC sessions. Each decoded and displayed the four source grayscale values exactly and disconnected to idle with the display modes restored. The first-packet log recorded 200 ms from the receiver's packet wait. The separate pixel check ran after diagnostic polling and moving the receiver to the other screen. Its timing includes those steps.

The M367FC with Android 0.3.314 (334) used the original LAN pairing with the installed Rust Host. The 4K HDR sessions showed their first desktop frame in 1.157–1.487 seconds. All eight grayscale steps remained distinct in both directions across four strips. Four Android stylus coordinates landed within one Windows pixel. AV1 Main 10 moving-photo playback on WGC presented 852 frames in 14.27 seconds, averaging 59.65 FPS. P95 presentation interval was 25.01 ms. One interval reached 58.34 ms.

The same tablet and 30-patch desktop chart were sampled three times in AV1 HDR and three times in AV1 SDR, converting the tablet screenshot's Display P3 profile to sRGB. SDR used WGC and matched the desktop within two 8-bit values per channel. HDR used WGC PQ and retained the order of the highlight shades, but the values in the screenshot were compressed. White changed from RGB 255 to 167, midpoint gray from RGB 128 to roughly 103, and red from (216, 48, 48) to (170, 43, 42). This comparison covers the Android screenshot rendered in sRGB. It does not measure panel luminance or isolate the allocation of adjustments among Windows desktop HDR, Android composition, and screenshot conversion. The original Android HDR setting was restored.

An authenticated management restart withdrew the worker while the Rust Windows service stayed running. The supervisor started a replacement, which answered the configuration probe within 2.049 seconds with eight pairings and matching profile digests. The original tablet pairing then showed an HDR frame in 1.222 seconds and disconnected to idle. A new Windows boot and sign-in remain to be tested. The session-level system settings identified in the [function audit](luna-native-function-audit.md#windows-串流会话的系统设置) and physical-network impairment cases remain open.

## HDR signal and tablet screenshot comparison

Windows reported a 240-nit SDR reference white on its HDR output. The installed capture helper streamed a chart through its raw WGC PQ path and native AV1 and HEVC Main 10 encoders. Both bitstreams reported Rec.2020 primaries, the Rec.2020 nonconstant matrix, ST 2084 transfer, and limited 10-bit range. All eight neutral patches matched between raw capture and both decoded keyframes. Decoded white was 239.81 nits. A second capture measured fourteen patches, including saturated and mixed colors. The largest per-channel difference from Rec.2020 linear values computed from the SDR chart and Windows reference white was 2.84 nits with either codec.

Normal and native-color Android captures returned a P3 PNG with an sRGB transfer and no gain map. Both produced the same white, gray and red values as the earlier HDR screenshot. Forced DPU capture returned an error on this tablet and produced no image. The decoded bitstreams establish the Windows-side signal. Physical panel luminance and the division between display and screenshot tone mapping remain open. The existing SDR option reproduced desktop color within two 8-bit values per channel in this setup. Source HDR output and tablet settings were retained.
