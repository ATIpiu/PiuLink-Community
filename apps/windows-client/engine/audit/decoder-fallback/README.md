# Windows decoder selection

The Windows Qt FFmpeg receiver asks the Rust core which decoder class to try next. The Qt adapter still opens the native decoder and renderer and preserves the set of failed hardware decoders across attempts. The decoder override, codec enumeration and renderer implementations remain in the native adapter.

`verify.py` extracts the fallback block from Moonlight Qt commit `f786e94c7b2f943e24e65d7d74deb539b827fc84`. It builds one optimized MSVC executable with that block and one with patch 0027 linked to the production Rust function via the shipping header. RustAnything 5.0.2 records the original and replays the candidate.

All 384 cases matched on Windows x64, comparing attempted stages, the failed-decoder set size, software candidates, whether hardware was permitted for a software candidate, and the final success flag. The cases combine three decoder preferences, all 64 success masks across six stages, and two conditions for recording a terminal hardware failure. Codec and renderer initialization outcomes are supplied by the fixture. Physical GPU initialization requires a streaming session on the corresponding hardware.

Run in a Windows x64 developer environment with a local clone containing the pinned commit. The driver creates a separate output directory for both binaries, the RustAnything recordings, and replay.json.

```powershell
python verify.py --source <moonlight-qt> --rustc <rustc.exe> --rust-anything <rust-anything.exe> --output <scratch>
```

The MSVC and Windows SDK installations can be selected with `--msvc`, `--sdk` and `--sdk-version`.
