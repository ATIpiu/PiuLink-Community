# Encoded packet boundaries

RustAnything 5.0.2 recorded six native runs through the original `packet_raw_avcodec` accessors in Sunshine's `video.h` and replayed all six against the Windows Host's Rust frame reader. A single NVENC encode feeds a NUT container and a raw payload file through FFmpeg's tee muxer. The C++ reference demuxes NUT through the bundled FFmpeg DLLs. The Rust side consumes the raw payload and the encoder's final packet sizes and keyframe flags. Each comparison checks the complete packet sequence, sizes, keyframe states and 64-bit FNV-1a payload fingerprints.

Fixtures cover AVC, HEVC and AV1 with one frame and thirteen frames each (42 encoded packets total). The single-frame fixture verifies delivery at end of stream. The production reader receives each encoded packet as soon as its bytes are available. It handles the final frame and AV1 without waiting for a following Annex B delimiter.

```text
python verify.py --source PATCHED_SUNSHINE --ffmpeg-include FFMPEG_INCLUDE --ffmpeg FFMPEG.EXE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

On the Windows candidate, the installed previously paired client negotiated 1280×720/30 AV1 SDR, displayed four successive black/white marker changes, delivered F15 and reproduced the left/right PCM markers. The host returned to idle. The automatic AV1 path probes a hardware encoder and keeps software AV1 disabled by default, as in the Sunshine build.
