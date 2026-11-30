# Windows color contract

RustAnything 5.0.2 recorded 96 inputs twice against Sunshine's unmodified `src/video_colorspace.cpp` and replayed them against `host/src/colorspace.rs`. The run on 2026-11-29 passed 96/96 with zero skipped. The file in the recovered PiuLink device-access overlay and the patched checkout matched. Its LF-normalized SHA-256 is `b402e09fce82fbc367dfa60d3c5ed27656f5a0f22ec87334285dd907cf2bf47e`.

Each case varies the requested CSC mode (−2 through 9), dynamic range (−1, 0, 1, 2), and display HDR flag. stdout includes the selected standard, HDR classification, range, depth, five FFmpeg/SWS fields and both sets of sixteen shader coefficients serialized as IEEE 754 bit patterns. stderr includes original diagnostic messages. The C++ driver uses the original FFmpeg headers, two config integers and a text log sink. The Rust driver imports the production module directly.

Run the following with paths for the local build environment. Each invocation creates a new private working directory with the original snapshots and replay report.

```text
python verify.py --source PATCHED_SUNSHINE --ffmpeg-include FFMPEG_INCLUDE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The Windows Host's AVC path uses the verified SDR color metadata. HDR surfaces, shader dispatch, conversion by the GPU, encoder bitstream metadata and the picture on the receiving display have separate verification boundaries.

## Windows SDR desktop on an HDR output

Local development suite 0.2.185.21 was tested on 2026-11-30. On the active 3840×2160 HDR monitor, requesting BGRA from Desktop Duplication raised input grays 80 and 128 to 135 and 210. Inputs 170, 210, 232 and 250 all became 255. The corresponding FP16 scRGB samples remained distinct. The original modified Sunshine shader in `convert_linear_base.hlsl` multiplies linear samples by the selected output's SDR white scale before clipping. The Rust Host now chooses an SDR GDI capture of that monitor if Windows Graphics Capture fails. Ordinary SDR outputs retain Desktop Duplication as the alternate source. Both alternate sources can use NVENC, including AV1. GDI resolves the output's physical rectangle with `EnumDisplaySettingsW`. DXGI reported a virtualized 2560×1440 rectangle on this machine at 150% scaling.

- Installed Windows receiver on isolated loopback, using its existing pairing and an authenticated QA grant. Rejecting each WGC encoder start forced the alternate capture path. H.264 and AV1 both displayed four alternating black/white markers on the second monitor. Both received F15 and separate left/right audio markers and returned to idle. The AV1 receiver's 21 SDR patches differed from source by at most one 8-bit RGB level. The physical regression test `av1_recovers_from_unavailable_graphics_capture_at_the_negotiated_size` also decoded a 1280×800 recovery frame.
- The original M367FC LAN card rendered twice against the installed service over WGC/AV1. Tap to first render took 1.231 and 1.027 seconds. Converting three screenshots using their embedded Display P3 ICC profile before comparing to sRGB gave a maximum channel error of two levels across 30 patches. A separate movement trial recorded 962 presented frames over 16.758 seconds, 57.34 fps, a 25.01 ms 95th-percentile interval and one interval above 50 ms.
- GDI at full desktop size measured 26.37 encoded fps over 300 AV1 frames at a 4K/60 request. This is an encoder-side fallback measurement. The original GPU FP16 conversion, HDR stream output and sustained 4K/60 fallback remain open. SDR screenshots do not measure the tablet panel's physical luminance. Suite upgrade retained all seven pairing records and the Host identity. The 96 original RustAnything color cases replayed with no differences.
