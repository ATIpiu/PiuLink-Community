# Windows video packet pacing

RustAnything 5.0.2 recorded 28 cases from the original `.21-device-access` engine DLL and replayed them against the shared Rust implementation. All 28 matched, with zero skipped. Each line compares the number of datagrams in the next batch, the deadline offset in nanoseconds or the absence of a wait, and the cumulative offset at the end of each FEC block. The inputs include short frames, four-block frames, invalid sizes and boundary sizes for Windows UDP segmentation.

The standalone Host now uses the shared pacing and Windows segmented-send routines, the local interface selected by RTSP, and a Windows waitable timer. It carries the final send deadline across frames. Adapters that decline a batch receive the same sealed datagrams through the single-datagram path. Windows tests exercise the actual socket and a previously paired installed Windows receiver completed a 720p30 AV1 session on the candidate.

```text
python verify.py --shipping-dll PIULINK_NVENC_RATE.DLL --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```
