# RTSP ANNOUNCE and audio bandwidth

The standalone Windows Host uses the announcement parser and video bandwidth calculation originally shipped in the PiuLink Sunshine DLL. The stereo quality indication from the RTSP Host header takes precedence over the SDP quality field. The same decision sets the actual Opus encoder to 96 or 512 kbps. A configured session bandwidth reserves room for audio, FEC and transport overhead. With no configured bandwidth the negotiated maximum is used unchanged.

The native driver links the shipped DLL, uses the original stereo Host-header condition from `rtsp.cpp`, and reads all six encoder bitrates from the original `audio.cpp`. The Rust driver uses the production Host modules. The 96 cases cover absent and explicit bandwidth, malformed and missing fields, quality flags and headers, client refresh rate and first-occurrence precedence. Surround uses the SDP quality flag and the negotiated channel count to reserve video bandwidth. The 36 additional cases cover six and eight channels with both quality settings and different Host headers. See [speaker mapping and decoded audio](../surround/README.md).

```text
python verify.py --source PATCHED_SUNSHINE --shipping-dll PIULINK_NVENC_RATE.DLL --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```
