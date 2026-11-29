# Fractional Windows capture and encoder frame rates

RustAnything records the original `framerateX100_to_rational` from the retained PiuLink Sunshine `src/video.h`, linked against the Windows codec runtime's libavutil. The Rust driver calls the same `FrameRate::negotiated` used to configure the Windows capture source. There are 70 cases for integer defaults, the bounds of the client's valid refresh range, NTSC rates including the 23.97 and 23.98 aliases, and other fractions. All 70 replayed without a difference.

The standalone Host applies the selected rational to WGC and Desktop Duplication. WGC retains the time gaps between actual images. The media sender maps encoder PTS to the 90 kHz RTP clock and starts a new mapping when it replaces the capture process. The first packet from each process anchors that process's clock. These replay cases verify the rational values. End-to-end timing and the client's presentation remain separate measurements.

```text
python verify.py --source PATCHED_SUNSHINE --ffmpeg-include FFMPEG_INCLUDE --avutil AVUTIL_DLL --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```
