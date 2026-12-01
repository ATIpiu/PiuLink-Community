# Windows client Opus negotiation

The Windows receiver uses Rust to interpret the Opus configuration in the RTSP DESCRIBE response. Rust supplies the existing decoder with the sample rate, number of streams, coupled streams, and channel mapping for normal and high quality. The 5.1 fallback for older Hosts and the GameStream LFE reorder are preserved. For invalid parameters the same error codes reach the RTSP caller. Diagnostics identify the requested channel count and parser error code.

```powershell
python verify.py --source $pinnedQt --cc $gcc --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 248 cases against the Opus routines extracted from the pinned Moonlight C source. The outputs compare status, the high-quality flag, both complete output structures, and their partially written values when parsing fails. Cases include stereo without SDP, legacy 5.1, normal and high-quality surround, unrelated payload types, truncated mappings, and invalid digits at each position.

The Windows x64 `6.1.0-piulink.23` build used the existing Windows pairing on an isolated port. Two stereo sessions and four surround sessions presented video at 60.0–60.2 FPS and captured the 719 Hz front-left and 1193 Hz front-right tones in decoded PCM. The Rust Host recorded 256 and 1,536 kbps for 5.1, and 450 and 2,048 kbps for 7.1. All six sessions returned the Host to idle. Playback was captured at the SDL PCM sink. The source had two channels, so physical rear-speaker output remains untested. The build ran alongside the installed suite.
