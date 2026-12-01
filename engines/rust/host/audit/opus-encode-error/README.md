# Opus encode failure in the Windows Host

RustAnything compared 70 runs of the pinned Sunshine `audio.cpp::encodeThread`
loop with the native Rust audio sender. Both loaded the same real Windows Opus
DLL (SHA-256 `995E23C399522546397F9059F10365702DEC3CEADBAF34B8ECD4C5E977822603`).
The candidate used the Host's encoder creation, packet loop, encryption, FEC,
UDP send and worker join. A test hook changed arguments for one encode call.
The DLL returned the error itself. The UDP receiver ran on Windows loopback.

The matrix covered 2, 6 and 8 channels at 5, 10, 20, 40 and 60 ms. An invalid
frame length on calls 1, 4 and 5 produced `OPUS_BAD_ARG`. A one-byte output
buffer on call 5 of a surround stream produced `OPUS_BUFFER_TOO_SMALL`.
For each layout and duration a successful eight-frame run provided a control.
The traces agreed on the number of encoder calls, data packets, encoder
destructions, negative return code and whether audio stopped at the error.
Only completed groups of four data packets produced the two repair datagrams.
The failing call and all subsequent frames emitted zero data or repair packets.
The Rust worker reported the SDK's error description and was joined once.

The C++ reference stops a queue shared by the broadcast thread. The Rust Host
stops the failed session's audio worker. The media loop reports its error
and continues with the other media workers. The replay checks the affected
audio stream. The dual-session test below covers the other viewer.

```powershell
python verify.py --reference SUNSHINE_GIT --ffmpeg PATH_TO_FFMPEG_BESIDE_OPUS_DLL --cxx G++.EXE --cargo CARGO.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

## Paired Windows playback at 10 ms

The Windows Sandbox ran a copy of its installed Host executable in an
isolated profile with the saved Host and Qt client certificates. The Host
SHA-256 was `B993039BFCB062D563C3CF01C9DB4378BA75C3640EE82B92AFA1C9AC824E786D`.
The installed Qt client reused its pairing. With its standard SDL audio
backend and a requested video bitrate of 4,000 kbps, the normal RTSP offer
negotiated 10 ms. The Host reported 48 kHz stereo Opus at 96 kbps over
encrypted RTP. SDL wrote 2,545,920 bytes of decoded float PCM to disk.
The 419 Hz left and 529 Hz right markers each matched eight 100 ms windows
on the intended channel. This check measures decoded channel output.

The renderer reported 33.268 FPS. From a close request the playback window
disappeared in 95 ms, the Host reported idle at 312 ms and the client
process exited at 506 ms. The QA workspace contains
`work/windows-sandbox-qa/0.2.185.68/results/qt-opus-ten-ms-0d5c5514-53419-verified.json`,
its guest report and decoded PCM. The normal Windows Qt offer selects 5
or 10 ms.

## Paired Windows playback at 20, 40 and 60 ms

Three real Windows Sandbox sessions reused that previous guest pairing over
loopback with the release Rust Host built at `298d3c8`. A SHA-256 comparison
matched the installed Qt receiver to its retained qmake release build.
The diagnostic receiver links those release objects and libraries with one
substitute SDP translation unit. It starts from the normal 4 Mbps video
offer, changes the 10 ms SDP attribute to an explicitly requested long
duration, and records that same value in the normal receiver state.
The release client continues to select 5 or 10 ms automatically.

The staged Qt `AudioStream.c` accepts datagrams up to 1,400 bytes and passes
`48 * AudioPacketDuration` sample frames per channel to the renderer.
The RTP queue passes the duration to its normal Rust reordering code.
The Qt Opus decoder provides that buffer capacity to
`opus_multistream_decode_float` and submits the returned number of samples.
SDL allocates a packet-sized buffer using the channel count and sample type.
Those receive, decrypt, reorder, decode and render objects come directly
from the matching release build.

At 48 kHz stereo and 96 kbps the Host logged the requested duration and
encrypted RTP in each session. The previously paired receiver reported
first audio, displayed the desktop, and wrote its decoded samples through
SDL's disk driver. The test played independent 419 Hz left and 529 Hz right
markers through the Windows render endpoint.

| Packet ms | Frames per channel | Left / right matching 100 ms windows | Renderer FPS | Close to Host idle ms |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 960 | 8 / 8 | 32.901 | 411 |
| 40 | 1,920 | 8 / 8 | 32.803 | 596 |
| 60 | 2,880 | 9 / 7 | 33.531 | 683 |

All three clients exited with code zero. Each timing is one sample. The
receipt covers decoded stereo in the sandbox. The physical speaker output,
long-duration 5.1/7.1 playback and performance on a remote network remain
unmeasured by this run. The guest's WASAPI capture reported discontinuities
in all three sessions and zero capture-buffer overflows.

`long-duration-sandbox.json` records the hashes, marker counts and timings.
To rebuild the diagnostic receiver, open an x64 MSVC developer shell and run
`python build_long_duration_receiver.py QMAKE_RELEASE SCRATCH --installed-sha256 HASH`.
Use the retained release objects whose original executable matches the guest.
The guest fixture delta is `long-duration-sandbox.patch`; its parent fixture is
`work/windows-sandbox-qa/0.2.185.68/input/route-restart-proof/Test-KnownAudioClient.ps1`.
The runnable copies in the QA workspace are under `input/long-opus-proof`.
Use `-Port 53419 -Capture wgc -VideoDecoder hardware -DisconnectOnly -StreamBitrateKbps 4000`
with `-DiagnosticDuration` set to each duration and a unique `-ResultTag`.
To recheck the three retained receipts and PCM files, run
`python verify_long_duration_capture.py PATH/TO/results long-opus-1a9cbfe9`.

## Two paired viewers during an encoder failure

Windows Sandbox ran two installed Qt processes using distinct, previously
paired certificates and a single diagnostic Host built from `8f366db`.
Both clients used stereo H.264 desktop sessions over loopback. Their normal
video bitrate settings negotiated 5 ms and 10 ms Opus respectively. Both
received the initial 311 Hz left and 677 Hz right markers in eight 100 ms
windows per channel. The diagnostic patch shortened exactly one frame offered
to the real Opus encoder on the 5 ms sender after 1,857 successful packets.
The library returned `OPUS_BAD_ARG` and the Host logged the worker's exit.

The next stereo marker started after the SDK error. The affected receiver
had zero windows containing its 419 Hz left or 529 Hz right tone. The other
receiver decoded eight windows of each. Two subsequent source color changes
produced 363 and 409 matching sample points inside that receiver's window.
Its reported rate was 29.97 FPS, its telemetry sequence advanced from 3 to
6, and the Host's RTSP PLAY count stayed at two.

Closing the affected viewer left the survivor connected. The survivor's
process exited in 483.4 ms after its window close request. The first Host
idle check, made after process exit, observed idle at 501.7 ms. Reconnecting
the affected client with the same certificate produced seven left and eight
right windows of a fresh 733 Hz and 977 Hz marker. Both pairings persisted
and the Host returned to idle. This run covers two receiver processes on one
Windows Sandbox desktop with SDL disk output. The diagnostic build ran from
a separate directory and used the installed codec DLLs.

The recorded counts are in `dual-session-sandbox.json`. The exact diagnostic
source change is in `dual-session-sandbox.patch`. The local QA workspace keeps
the guest script under `work/windows-sandbox-qa/0.2.185.68/input/dual-opus-fault`
and `dual-opus-01.json` with the three raw captures in its results folder.
To independently check the channel markers, run
`python verify_dual_capture.py PATH/TO/dual-opus-01.json`.
