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

The read-only baseline for an upgrade from installed suite 0.2.185.46 to candidate 0.2.185.51 recorded eight existing pairings and bound the check to the extracted binaries. The installed Rust streaming service was running and automatic. No Sunshine service was registered. The candidate awaits an actual in-place upgrade, Windows reboot and playback from its installed service. Original-pairing tablet playback, sustained motion, HDR and physical-network loss checks for this candidate remain open. The session-level system settings identified in the [function audit](luna-native-function-audit.md#windows-串流会话的系统设置) also remain open.

## Functional follow-up with Windows and the physical tablet

The extracted 0.2.185.51 Host and Windows Client completed three local sessions with the retained pairing, including a disconnect and reconnect. First visible desktop frames arrived in 2.299, 1.919 and 2.406 seconds from receiver process startup. Rendered rates were 60.2, 60.0 and 60.3 FPS. The SDR chart run verified all 56 transitions. A launch without a prepared display lease returned 403 and left the Host idle. The RTSP and media diagnostics recorded normal session cleanup.

At the same source revision, the Windows Rust Host suite passed 105 tests with 20 ignored in the default run. A separate integration suite passed 45 tests with two ignored. A targeted run of 14 NVIDIA tests included disposable driver profile fixtures. RustAnything 5.0.2 replayed seven service stop decisions and 27 NVIDIA profile decisions against the pinned original. Service stop, wait deadlines and fallback were simulated in the replay. The installed service did not stop during this follow-up.

The M367FC ran Android 0.3.314 (version code 334) and used its existing paired card over Wi-Fi to the installed 0.2.185.46 Rust Host. Five connections presented the desktop, with first frames in 1.142–1.882 seconds from the tap. The final 4K HDR grayscale check preserved all eight steps in both directions across four strips, with at most one code of within-patch P95–P5 spread. Two earlier checks sampled while the tablet's trust notification covered the bottom strip. A cropped capture identified the notification, and the repeat sampled after it cleared.

The AV1 Main 10 WGC HDR moving-photo session presented 852 frames over 14.24 seconds at 59.75 FPS. Presentation interval P95 was 25.01 ms and the maximum was 49.99 ms. A separate session sent four Android stylus events into the Windows chart with a maximum pointer position error of one pixel. The installed Host returned to zero streams and no running app. The tablet results cover the installed baseline. The candidate still needs tablet playback after an actual upgrade and reboot.
