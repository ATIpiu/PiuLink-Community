# Video repair packet layout

For PiuLink's shipped `.21-device-access` build, supply `--shipping-dll <path-to-piulink_nvenc_rate.dll>` and its matching source overlay. That version calls the DLL to select its blocks. Its 108 recorded cases also matched the production Rust frame layout across all 2,448 inputs. The standalone Host directly reuses the port in `integration/wire/layout.rs`.

On Windows, RustAnything 5.0.2 passed all 108 cases with zero skipped. The cases cover 2,448 encoded frame layouts against the actual splitting and parity-counting statements extracted from the patched Sunshine `src/stream.cpp`. The C++ driver supplies byte-accurate full and partial last packets. Every output lists the data shard count, repair shard count and wire percentage for each FEC block.

The matrix includes 256-, 1024- and 1472-byte negotiated packets, six redundancy percentages from 1 through 255, minimum repair counts 0, 1 and 2, transitions at each of the four block capacities, and a largest representable 4,092-packet frame. The Rust sender uses the default 20% and now follows the client's negotiated repair minimum. When a frame is too large for Reed-Solomon, the sender distributes it across four wire blocks. A separate test covers an unrepresentable minimum and rejects an unrepresentable frame size.

```text
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

The installed originally paired Windows receiver streamed 720p30 AVC from the updated candidate on loopback. Four black/white transitions, keyboard input, two decoded audio channel markers and session cleanup passed. These cases verify layout and negotiation. Radio loss, encoder recovery time on the tablet and user-visible motion quality need separate measurements.
