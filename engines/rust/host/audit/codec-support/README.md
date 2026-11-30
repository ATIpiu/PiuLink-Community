# Codec discovery and HEVC SDR

On Windows, RustAnything 5.0.2 recorded 25 discovery cases against the patched Sunshine `nvhttp.cpp` and `rtsp.cpp` and replayed all 25 successfully. They exercise 400 combinations of HEVC mode, AV1 mode, the three 4:4:4 flags and reference invalidation support. The comparison covers the numeric discovery mask, maximum HEVC luma and the codec-specific DESCRIBE lines.

```text
python verify.py --source PATCHED_SUNSHINE --limelight-header MOONLIGHT_COMMON_C/src/Limelight.h --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The standalone Host enables 8-bit HEVC after probing the bundled codec runtime. Native NVENC and software x265 both produced 1280×720 access units that FFmpeg independently decoded in the opt-in Windows test. The installed originally paired Windows client used encrypted RTSP to negotiate HEVC and displayed all four black/white changes on a second monitor. Both stereo channel markers, return input, and return to idle passed. HDR, 4:4:4 and AV1 capture and encoding require their own implementation and end-to-end validation.
