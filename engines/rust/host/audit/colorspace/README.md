# Windows color contract

RustAnything 5.0.2 recorded 96 inputs twice against Sunshine's unmodified `src/video_colorspace.cpp` and replayed them against `host/src/colorspace.rs`. The run on 2026-11-29 passed 96/96 with zero skipped. The file in the recovered PiuLink device-access overlay and the patched checkout matched. Its LF-normalized SHA-256 is `b402e09fce82fbc367dfa60d3c5ed27656f5a0f22ec87334285dd907cf2bf47e`.

Each case varies the requested CSC mode (−2 through 9), dynamic range (−1, 0, 1, 2), and display HDR flag. stdout includes the selected standard, HDR classification, range, depth, five FFmpeg/SWS fields and both sets of sixteen shader coefficients serialized as IEEE 754 bit patterns. stderr includes original diagnostic messages. The C++ driver uses the original FFmpeg headers, two config integers and a text log sink. The Rust driver imports the production module directly.

Run the following with paths for the local build environment. Each invocation creates a new private working directory with the original snapshots and replay report.

```text
python verify.py --source PATCHED_SUNSHINE --ffmpeg-include FFMPEG_INCLUDE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The Windows Host's AVC path uses the verified SDR color metadata. HDR surfaces, shader dispatch, conversion by the GPU, encoder bitstream metadata and the picture on the receiving display have separate verification boundaries.
