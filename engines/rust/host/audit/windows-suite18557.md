# Windows suite 0.2.185.57 candidate

This Windows x64 development bundle uses the `afc85cf` snapshot. It contains
Host 0.2.232 and Client 0.2.81 with Qt receiver 6.1.0-piulink.46. It includes
the valid signed ShareTarget and production activation metadata. The outer
bundle is unsigned and does not include a new microphone driver.

```text
PiuLink-Windows-0.2.185.57-win-x64.exe
SHA-256 F9A97635D231A8299BCAB0B7E90E5C82E95D22A3EE5A428A6F82E34135315533
```

Offline extraction verified the service registration, restart callback,
upgrade guard and persistent identity rules. All 1,016 Host and 962 Client
paths matched their MSI inputs. The Rust Host executable, Rust service,
DXGI helper and Qt receiver matched the intended runtime digests.

The extracted binaries used the existing Windows pairing to stream HEVC
720p60 over loopback. WGC rendered at 60.0 FPS and Desktop Duplication at
59.9 FPS. Both decoded stereo markers, accepted a live target of 4,600 kbps,
and returned idle with audio and process priority restored. All eight
gray levels remained distinct in both directions. The maximum difference
between paths was one gray level. The first video packets arrived after
1.880 s and 2.079 s from receiver startup.

The installation baseline was the active `.51` suite with nine paired
devices and the Rust service running. The offline and original-pairing
loopback checks complete the candidate preflight. The installed upgrade,
Windows reboot and post-reboot playback from the original Windows client
and tablet remain open.
