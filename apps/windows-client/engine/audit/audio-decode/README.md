# Windows RTP audio decoder input

The Windows engine uses the shared Rust audio decoder input for normalized RTP. Rust tracks the data sequence, dispatches packet-loss concealment, constructs the CBC IV, decrypts encrypted audio, and delivers Opus bytes. The native adapter logs the original diagnostics, keeps Moonlight's debug check for the Opus header, and calls the existing Opus playback callback. Both direct submission and queued audio use the same Rust path.

Run from an x64 MSVC developer command prompt with the pinned Qt source and its Windows libraries present.

```powershell
python verify.py --source $pinnedQt --cargo $cargo --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything compares 147 audio input sequences against the original pinned Moonlight C decoder path and its OpenSSL implementation. It compares all delivered bytes, sequence state, packet-loss diagnostics, and debug check results. Fixtures include clear audio, PKCS#7 boundaries, 16-bit sequence and 32-bit IV rollover, missing packets, corrupted padding, and receive recovery. Four additional checks confirm rejection of header-only input, negative and oversized lengths, and encrypted input with no Opus bytes.

The packaged-path development receiver `6.1.0-piulink.57` ran two
concurrent streams with the existing Windows pairing. HEVC and H.264
both rendered at 60 fps. After the Host's WASAPI endpoint moved from
24 to 16 valid bits, both receivers decoded 419 Hz on the left and
529 Hz on the right in the original sessions. The remaining receiver
continued receiving audio after the first disconnected. Closing the
last session restored the Host's audio state.
