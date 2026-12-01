# Windows surround audio

The Host captures interleaved 48 kHz float PCM through WASAPI. It uses the endpoint's native channel mask when the speaker count matches. Otherwise it requests the Windows stereo, 5.1 back-speaker or 7.1 surround layout with shared-mode conversion. RTSP negotiates two, six or eight channels. Both the sender and receiver load their existing Opus libraries.

The ANNOUNCE audit compares bandwidth and normal/high quality with the shipping DLL and source. The separate DESCRIBE audit records ten mapping lines from the original Windows source. Seven are byte-equivalent after normalizing line endings. Three normal-quality maps changed intentionally. Original Sunshine rotates only the first six entries when advertising standard 7.1 and directly advertises custom maps for normal quality. Moonlight rotates through the last channel when reading the normal-quality line. The Host now applies the inverse rotation over the negotiated channel count for both standard and custom layouts. The high-quality line retains the encoding map. The audit checks the exact values on both sides of all three differences.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The speaker test sends a tone on one input at a time, passes the Host's actual DESCRIBE through the receiver parser, encodes with the production Host encoder, and decodes with the bundled Opus multistream decoder. It checks energy on the intended channel and a power ratio above 10 against every other channel. It covers normal and high quality, 5, 10, 20, 40 and 60 ms, stereo, 5.1, 7.1 and reversed custom surround maps. It checks constant compressed packet size across changing speakers and bounds the repair datagram including PKCS#7 padding. A RustAnything comparison matched the original frame-size calculation at all five durations. Longer-duration playback with an original paired receiver remains open.

The wire parser accepts the range-checked layouts recognized by pinned Sunshine. Before advertising a custom layout, the Host also checks that each coded channel has an input and that coupled streams fit within the total stream count. The bundled Opus encoder returned `-1` when asked to initialize a repeated-index 5.1 layout. The Host selects its standard advertised layout for such offers, which preserves usable audio. The bundled-opus speaker test passed for the standard layouts and reversed, unique custom 5.1 and 7.1 mappings.

RustAnything matched the pinned `cmd_announce` parser in ten cases, including
repeated indices, invalid bounds and length, mismatched channel counts, and
coupled counts above the stream count. The Opus capability guard applies during
layout selection after wire parsing.

The shipping receiver accepts datagrams up to 1,400 bytes. After the 24-byte repair header and AES padding, the largest usable Opus packet is 1,375 bytes. An unconstrained high-quality target at 10 ms could starve the last coded stream. The Host caps the encoder's bitrate to fit the negotiated duration before encoding.

```powershell
$env:PIULINK_FFMPEG = (Resolve-Path 'STAGED_ENGINE/codecs/ffmpeg.exe').Path
cargo test --locked --manifest-path engines/rust/host/Cargo.toml negotiated_speakers -- --ignored
```

On suite 0.2.185.16 the installed Windows receiver and the installed Rust binary streamed four sessions on an isolated loopback port using their pre-existing pairing. At 5 ms the encoder reported 256 and 1,536 kbps for 5.1, and 450 and 2,048 kbps for 7.1. Each receiver window displayed four desktop transitions, returned a keyboard event and rendered the two front-channel tones into the SDL PCM sink. The source was a two-channel Windows endpoint. The separate per-channel codec test verifies discrete surround signals; a physical multichannel endpoint and speakers remain untested.

## DESCRIBE wire response

Pinned Sunshine commit `14ffa6fdaa53f7b51512be2b3d24f3939695403c`, `src/rtsp.cpp:753–834`, writes every line of its SDP body with LF. Compiling that body with the pinned audio tables and reading its binary output yielded 316 bytes and nine LF characters for the base response with codecs and reference-frame invalidation disabled. The three encryption policies advertised supported/requested masks of 5/1 (never), 7/1 (optional), and 7/7 (mandatory). The Windows Rust Host requires all three encryption bits in ANNOUNCE and advertises 7/7. The other two policies remain outside its supported negotiation modes.

The Windows regression `describe_returns_complete_sunshine_sdp_over_encrypted_rtsp` opens five ephemeral TCP listeners and exchanges real encrypted DESCRIBE requests and responses. It compares the complete decrypted response, including CSeq, Content-Length, the CRLF header terminator, and every SDP byte. The cases use controlled encoder and input capabilities, covering the AVC-only case, HEVC and AV1 separately and together, reference-frame invalidation, gamepad capabilities, reversed custom 5.1 and 7.1 layouts, and fallback from repeated indices or embedded SDP line breaks. The base case reproduced a 325-byte mixed-ending body before the fix and passed at 316 bytes after it. The three intentional channel-map corrections above remain in effect.

Run from the repository root on Windows:

```powershell
cargo test --locked --manifest-path engines/rust/host/Cargo.toml describe_returns_complete_sunshine_sdp_over_encrypted_rtsp
```

The accompanying RustAnything replay in `audit/codec-support/verify.py` matched 25 pairs of HEVC and AV1 modes with 16 capability combinations per pair. The surround replay above matched seven original mappings and verified the three corrected values. The separate bundled Opus speaker test also passed with the LF-formatted SDP.
