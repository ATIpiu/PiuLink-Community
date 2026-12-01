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
audio stream. Continuity for a second paired viewer during an injected fault
remains open. The fault injection used a separate test binary.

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
or 10 ms. Coverage for 20, 40 and 60 ms currently comes from codec and
sender tests. Paired live playback at those durations remains open.
