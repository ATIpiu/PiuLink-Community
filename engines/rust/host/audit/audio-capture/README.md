# Windows audio endpoint changes and capture recovery

The Host registers an IMMNotificationClient for default render-device changes. The callback sets a flag. The audio thread checks the console-role endpoint identity before replacing its capture client. The Opus encoder, UDP socket, RTP sequence, timestamp and FEC group remain with the session. While capture is unavailable the sender supplies silence and retries opening the endpoint after 250 ms. A terminal error in the audio worker leaves video and input available.

RustAnything recorded 81 cases using the original PiuLink Sunshine .21 DLL. The native driver supplies an IAudioCaptureClient and a Windows event. The candidate calls the same continuous-frame reader used by the Rust Host. The comparison checks status, delivered PCM and remaining buffered samples for two, six and eight channels. It covers prebuffered audio, partial frames, silence, empty buffers, device invalidation and errors querying, reading and releasing a packet. All 81 matched.

```powershell
python verify.py --shipping-dll ORIGINAL_WINDOWS_DLL --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

On ATIPIU-5090 the paired Windows receiver opened the installed Rust executable on an isolated port. A 719 Hz left-channel tone played on the original console output, a 997 Hz right-channel tone on Steam Streaming Speakers and a 1,433 Hz left-channel tone after switching back. Suite 0.2.185.16 delivered the first and last tones, with no matching PCM window for the middle tone. Suite 0.2.185.17 delivered all three, each in ten consecutive 100 ms analysis windows. The receiver showed desktop transitions before and after the switches in the same session. All three Windows default output roles were restored. In a separate run with Opus unavailable to the Host, the receiver still showed desktop transitions and sent F15 to the application.

During a live session, the following probe plays the three markers. It records the endpoint role identities before switching and after restoring. These records contain local device identifiers. Receiver-side PCM analysis is needed to verify arrival.

```powershell
.\switch-and-play.ps1 -AlternateName 'Name of a second active Windows render endpoint' -Record "$env:TEMP\piulink-output-roles.json"
```

The original paired M367FC also streamed from the installed service over LAN through a round trip between endpoints. This checked session continuity. Tablet speaker output was not recorded. The machine-wide Windows Audio service was left running.

## WASAPI format diagnostics

The Rust loopback logs the format after Windows starts the audio client. The description preserves the original distinction between PCM and float, valid bit depth, sample rate, stereo, both 5.1 speaker layouts, 7.1, and the fallback for an unrecognized layout. RustAnything compared 90 format descriptions against the pinned Sunshine function. All matched. The Windows endpoint reopened during a live loopback test and reported `F32 48000 2.0` twice. The paired Windows receiver also displayed two gray changes in an isolated session on the same Host build.

## Event-driven Windows capture and thread scheduling

The Rust Host initializes shared-mode loopback with an auto-reset event and registers it before starting the audio client. The device event controls when the Host drains Windows samples. The sender keeps its existing RTP cadence and uses any already buffered samples before padding the remainder with silence. The audio thread registers with Pro Audio MMCSS and reverts that registration as it exits. MMCSS is best effort so failure to register still allows audio playback.

The RustAnything replay against the original .21 shipping audio DLL matched all 99 cases. The 18 new cases exercise an unsignaled event and an invalid event handle across three channel layouts and three levels of buffered audio. The Windows COM callback test confirms that render notifications set the change flag, that querying it consumes it, and that capture, device state, add, remove and property notifications leave it clear. The separately run Windows endpoint test reopens a real audio endpoint after invalidation.

An isolated Rust Host streamed to the original paired Windows Client .33. PCM captured by the receiver contained the three ordered markers at 719 Hz, 997 Hz and 1,433 Hz in the expected channels across a physical-output to Steam-output round trip. The Host attached three times, all three default output roles were restored, and the same video session rendered another gray value after the switch. In the 7.1 session, each of eight markers was received on the correct decoded speaker channel. Disconnect restored all three output roles and the original format without a pending journal. In a separate trial a configured but unavailable audio sink produced no audio packets, and the paired receiver still showed two desktop changes.

The Host currently uses continuous audio. The original client's optional noncontinuous behavior and capture initialization failure injection remain separate coverage gaps. This candidate was exercised from an isolated directory.
