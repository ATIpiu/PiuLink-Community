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
