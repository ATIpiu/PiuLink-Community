# Windows capture for compatibility encoders

For SDR streams using a compatibility encoder, the Host captures WGC, Desktop Duplication, and GDI in Rust. The WGC and Desktop Duplication helpers emit NV12 at the negotiated size with color metadata supplied to the encoder. GDI takes a desktop snapshot into a top-down BGRA bitmap without a D3D device. It uses the physical monitor bounds and cursor position, and supplies the configured source size to the CPU scaler. The bundled FFmpeg process handles pixel conversion for GDI and codec operations. All three routes use the existing session recovery path after a capture worker stops.

## Differential and live cursor

```powershell
python audit/compat-capture/verify.py --ffmpeg $previousFfmpeg --helper $newCaptureHelper --rust-anything $rustAnything --output $scratch
```

The recorder uses the previous local Windows runtime's `gfxcapture` and `gdigrab` filters on controlled chart windows. On the two physical monitors, eight of eight RustAnything cases matched. The cases cover eight gray levels through both capture APIs, rejection of an invalid GDI output and successful capture after the failure. The test separately moves the real Windows pointer and checks both positions and that the background clears. Rust placed the pointer correctly on both displays. The previous GDI path misplaced the pointer on the negative-origin secondary display in the same fixture.

## Windows playback

The already paired Windows receiver played 1280×720 H.264 and HEVC with NVENC disabled in an isolated runtime. All four combinations of WGC or GDI with libx264 or libx265 sampled luma values `30, 225, 30, 225` in the actual receiver window. Each pair of samples straddled a forced capture worker exit and its replacement. Each receiver kept the same RTSP session through recovery and returned the Host to idle on disconnect.

An initial HEVC test stayed at “Waiting for IDR frame.” The bundled x265 generated a 2,310-byte encoder-info SEI between the parameter sets and the first slice. With Sunshine's `info=0` setting restored, the first slice on the synthetic control sample moved from byte 2400 to byte 90. The opt-in test checks that a software HEVC keyframe starts its first picture within the first negotiated video payload.

The opt-in bitstream test decoded two HEVC frames produced from Rust WGC and software x265 at 1280×720. A separate test rejected both forced-unavailable WGC paths and decoded an AV1 keyframe from a replacement Rust GDI capture at the negotiated 1280×800 size.

On the physical 3840×2160 desktop, encoding 90 frames at 1280×720 with libx264 took 3.771 seconds with the previous GDI input and 3.864 seconds with the Rust GDI input. Both inputs requested 30 FPS in this host-only test.

Suite 0.2.185.44 upgraded the installed Windows Host to 0.2.221. It retained the same eight pairings and Host identity. The Rust service ran with Sunshine uninstalled. The tablet's previously paired LAN card twice rendered the installed Host's 3840×2160 HDR desktop through native WGC in 1.318 and 1.078 seconds. The Host returned to idle after each disconnect.
