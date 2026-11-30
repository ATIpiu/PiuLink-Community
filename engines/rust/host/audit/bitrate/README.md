# Live bitrate on Windows

RustAnything 5.0.2 recorded the shipped PiuLink Sunshine control callback from the Windows .21 source overlay. All 46 bitrate and content-adaptive dispatch cases replayed identically on 2026-11-30. They cover valid limits, invalid values, short and long payloads, protocol versions and an unknown operation. The C++ recorder compiles the original capability and bitrate branches with observable mail and acknowledgement sinks. The recorder also compiles the original content-adaptive branch. Cursor control is outside this comparison. The Rust probe imports the production packet decoder and bitrate dispatch. Authentication and replay suppression are exercised in the Host test suite.

    python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH

Suite .33 first exposed encrypted live bitrate control. As of .36, capability queries report 5 for native NVENC and 1 for the compatibility encoder. Valid content-adaptive requests return 2 for on, 1 for off, or 0 if the encoder declines. Cursor control still returns zero. The Host accepts 500 through 150,000 kbps. It confirms a changed target after sending the replacement encoder's first keyframe. Encoder startup runs outside the media loop. The RTSP session, audio, RTP frame numbering and video cipher continue through the change.

The installed Windows receiver with its existing pairing opened a windowed H.264 session against the candidate on loopback. Its normal named pipe submitted each request. The test sampled a new rendered desktop color after each result and checked the Host's active encoder arguments and acknowledgement.

| Requested kbps | Host reply | Active encoder kbps | Result |
| ---: | ---: | ---: | --- |
| 2,200 | 2,200 | 2,200 | Lower target applied |
| 9,000 | 9,000 | 9,000 | Higher target applied |
| 150,001 | 0 | 9,000 | Out of range |
| 6,100 | 0 | 9,000 | Test stopped only the candidate encoder before its first frame |
| 6,100 | 6,100 | 6,100 | Retry succeeded in the same session |

The Windows receiver's telemetry echoes the requested value when a positive reply is unavailable. The recorder therefore uses the Host reply and the actual encoder process for these results. It does not treat telemetry as an independent readback of the acknowledged rate. Target kbps are encoder settings. The run did not measure sustained throughput or the worst frame interval at the transition.

The 0.2.185.33 Windows suite upgraded the installed Host to 0.2.210, retained seven pairings and its host identity, and ran the Rust service with Sunshine absent. M367FC connected using its original saved LAN card twice, rendering 3840×2160 after 1.119 and 1.183 seconds. Android presentation timestamps advanced in both sessions. The tablet received the unsupported content-adaptation reply and did not request a bitrate change during these samples. The installed Host returned to zero streams and zero current applications after each disconnect.

The current external FFmpeg backend opens a new encoder when the target changes. The original direct NVENC backend calls nvEncReconfigureEncoder on the current session. Direct reconfiguration, per-frame QP observations, adaptive target selection and cursor negotiation remain open.
