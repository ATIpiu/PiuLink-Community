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

This candidate was exercised from an isolated directory. Capture initialization failure injection remains a separate coverage gap.

## Client-selected continuous audio

The Rust Host honors the original `continuousAudio` launch and resume query. Missing or zero selects noncontinuous audio, and nonzero signed decimal integers select continuous audio. Invalid values are rejected. In noncontinuous mode an incomplete frame is held until Windows supplies the rest. The sender emits no RTP or repair packets for that sampling period. In continuous mode it pads the missing samples with silence and keeps sending. WASAPI can also supply a real silent buffer, which is encoded in either mode.

RustAnything compared 198 sample fixtures against the previous shipping DLL, including both modes over stereo, 5.1 and 7.1, with identical status, output samples and PCM remaining in the capture buffer. All 192 existing sink-selection and format comparisons also passed.

The original paired Windows receiver .33 omitted the option and had no first audio packet during a 1.25-second quiet interval on the Steam virtual output. The .34 build requests continuous audio for compatible Hosts and received audio packets before any tone played. With a warm-up tone before the stereo channel test, both delivered the two independent markers and continuing desktop frames. Without warm-up, .33 captured fewer windows of the first tone in the same test. Moonlight's initial audio synchronization can drop the first frames when sound and network audio start together. The .34 request lets synchronization finish while the output is still quiet.

Both sessions restored the original roles and endpoint format. The connected M367FC could reach the already installed Host over LAN but did not reach the isolated candidate's listening port. This run did not validate candidate playback on Android.

## First capture attempt

The Windows Rust worker attempts WASAPI capture immediately after route setup.
Subsequent attempts keep the negotiated period and rebase an overdue deadline to
avoid a catch-up burst. A RustAnything trace comparing the pinned Sunshine call
sequence matched first-attempt timing for 5, 10, 20, 40 and 60 ms periods. The Opus
fixture decoded stereo, 5.1 and 7.1 at all five periods.

The Release Host and original paired Windows receiver .43 played HEVC 720p60 at
60.1 FPS with a 5 ms Opus period. The receiver got continuous audio before the
tone began, matched both stereo markers and exited with the original output
roles and endpoint format restored. This run used an isolated Windows profile
and loopback transport.

## Buffered packets and overflow

The native Host reserves twice the larger of the WASAPI device buffer and the
negotiated Opus frame, in interleaved samples. For a 960-frame stereo device
buffer and a 240-frame Opus packet, this provides 3,840 sample slots. The prior
native Host reserved 2,880. When a burst exceeds capacity, the reader retains
the prefix that fits and releases the entire WASAPI packet. The Host counts
discontinuity and overflow notifications separately and reports totals when
that capture endpoint closes, keeping console I/O off the packet-reading path.

Pass `--source SUNSHINE_GIT_CHECKOUT` to the command above for both comparisons.
The pinned C++ code at `14ffa6fdaa53f7b51512be2b3d24f3939695403c` matched Rust
for 60 buffer capacities and 108 complete-packet cases. Those cases compared
delivered PCM, retained PCM, discontinuity and overflow counts, and the frame
count released to the driver. An independent comparison with the installed
PiuLink engine DLL passed 270 cases including sparse reads, device invalidation
and packet errors. These fixtures use synthetic device packets and Windows
events. They do not measure the frequency of overruns on a physical endpoint.

In a Windows Sandbox session the Release Host captured its default stereo
endpoint at 48 kHz and sent encrypted 5 ms Opus packets at 96 kbps. A paired
Windows Qt receiver wrote 2,551,680 bytes of decoded float PCM. Its 419 Hz left
marker and subsequent 529 Hz right marker each matched eight 100 ms windows.
The Host reported one WASAPI discontinuity and zero buffer overflows when
the client closed. The H.264 viewer reported 32.901 FPS for the 30 FPS request.
In this run a window close removed the viewer window in 107 ms, the Host
reported idle at 325 ms and the viewer process exited at 482 ms.
