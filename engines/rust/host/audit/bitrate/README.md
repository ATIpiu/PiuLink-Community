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

## Windows Rust client startup and feedback

The encrypted control request with operation 2 and value 2 reads the active encoder target from the current capture. It does not reconfigure the encoder. The existing rate-change request with operation 1 remains unchanged. The Qt .32 receiver distinguishes the RTSP transport budget, the last confirmed encoder target and the current requested rate. Live feedback starts after the initial readback. Older Hosts continue at the negotiated budget when the readback is unavailable.

RustAnything replayed all 46 existing C++ bitrate fixtures against the Rust candidate. Five Rust client policy tests covered the startup profiles, a 45 Mbps stream with continuing 1.2 FPS, loss response, bounded recovery and invalid telemetry.

The original Windows pairing displayed a HEVC 2560×1440 at 60 FPS desktop in five isolated sessions. The three automatic profiles negotiated 10,000, 8,000 and 15,000 kbps. The Host read back 7,308, 5,708 and 10,988 kbps respectively. The manual 45,000 kbps session retained a 34,988 kbps negotiated encoder target. A loopback trial repeatedly suspended the receiver for 800 ms to create presentation pressure. Rust requested 3,654 kbps from an initial 7,308 kbps, the Host acknowledged it, and the session disconnected normally. The receiver recorded two visible desktop transitions in each session. The original separate Windows computer and its LAN path remain to be retested.

Qt .33 adds an RTT baseline based on the current session and requires three elevated samples with meaningful video demand before delay alone reduces the bitrate. Stale or duplicate samples cannot build up pressure, and a static desktop cannot trigger a recovery probe. Seven Rust policy tests cover these paths, including a stable 280 ms connection and an increase to 520 ms. In paired playback with controlled receiver pressure, .33 repeated the change from 7,308 to 3,654 kbps and rendered a third desktop color after the acknowledgement in the same window. The Client's named pipe published both confirmed values as `engineTargetKbps`. With the older .51 Host on the same computer, .33 rendered at the 10 Mbps startup budget and stayed connected after the readback timed out.

Qt .56 adds the accepted decode-unit cadence to the emergency low-render
check. The decoder input bytes still determine demand for RTT, ordinary
pressure and recovery. A production Rust ABI test modeled a 45,000 kbps
encoder confirmation, 8,000 kbps of compressed input, 60 accepted frames
per second and 1.2 rendered frames per second. It requested 10,000 kbps.
A high-cadence, low-byte control trace with healthy rendering and elevated
RTT held its rate. Twenty focused policy tests and 100 portable Rust tests
passed.

In paired Windows playback with motion on the actual capture output,
automatic mode with a 45 Mbps cap negotiated a 10 Mbps startup budget.
The Host confirmed 6,008 kbps initially and then 6,608 kbps. The manual
10 and 45 Mbps requests received their respective Host acknowledgements.
Manual 45 peaked at 42.524 Mbps measured by the receiver. All three
1440p HEVC sessions rendered at about 60 fps on the development machine
and disconnected normally. The separate Windows computer that showed
the original 1.2 fps still needs to run this candidate.

Qt .57 applies the existing preference to the managed-overlay startup
budget. Balanced starts at 8 Mbps, stable at 6 Mbps and quality at
14 Mbps, with the configured ceiling still in effect. LAN and unknown
routes retain their existing budgets. The deployed receiver applied
all three budgets in paired playback when the fixture supplied the
managed-overlay route selection. All three rendered at around 60 fps.
Those sessions carried actual media on loopback.

Windows Client .58 exposes an optional hold-quality-on-loss setting on
automatic profiles. Older profiles default to off. The saved profile
passes the option through the Qt child process to the Rust controller.
The controller suppresses bitrate changes triggered solely by loss
and avoids a probe in a lossy window. It can still react to measured
decoder load, presentation stalls with incoming frame activity, and
independent sustained queue delay. The options ABI and managed profile
round trip are covered by the portable and client-core test suites.

The normal Qt .58 build streamed twice with the existing pairing on a
local Rust Host that intentionally omitted the same video frame sequence.
Both runs measured 80% peak frame loss. With hold quality off, the Host
confirmed a reduction from 4668 to 2334 kbps. With hold quality on, the
encoder stayed at 4668 kbps through the loss window. Playback in both
runs recovered to about 60 FPS after the omissions stopped. This test
used the loopback path and a 720p HEVC stream.
