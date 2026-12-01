# Native D3D11 encoder experiment

## Exact SDKs

The deployed codec set tested here is FFmpeg 8.1.2 with libavcodec 62.28.102 and libavutil 60.26.102. Its `ffmpeg.exe`, `avcodec-62.dll`, and `avutil-60.dll` match the Conda `ffmpeg-8.1.2-gpl_h6d5d71d_900` cache byte for byte. The cache supplies matching public headers and x64 MSVC import libraries. The shipped runtime has D3D11VA and NVENC. It lacks the QSV device backend and H.264 AMF and QSV encoder registrations.

The alternate audit-only SDK was built on Windows x64 from FFmpeg `fb216b5facde2c97cb0ce2e75fb3228aa5ac21fa` with AMD AMF headers and Intel oneVPL. It reports libavcodec 62.28.101 and libavutil 60.26.101. The SDK exposes H.264 AMF D3D11 and QSV hardware-frame configurations. Its headers, import libraries and runtime DLLs must be used together. Nothing in this directory is added to the shipped Host or codec bundle.

## Software control

Run from this directory with an exact SDK, its matching runtime directory, an existing x64 UCRT GCC, and a local FFmpeg executable. The compiler bridge emits constants and field offsets from the selected public headers during the offline Cargo build. The Rust binary checks the linked DLL versions before using the fields. The default `--inventory` mode only reads FFmpeg registrations.

```powershell
.\Test-SoftwareControl.ps1 -Sdk $sdk -Runtime $runtime -Gcc $ucrtGcc -Ffmpeg $decoder -Output $receipt
```

Pass `-ExpectMissingHardware` for the shipped 8.1.2 SDK. The harness checks for exit 2, `EncoderNotBuilt`, and no output file from the two explicit hardware modes. The report includes the binary hash, codec inventory, H.264 packet result and decoded luma.

The software control passed on both exact SDKs. Each encoded eight 320×240 H.264 packets at 30 fps, with consecutive timestamps and IDR NALs at frame 0 and frame 4. Three packets arrived before end of input, and five arrived after submitting the null frame. Receive then reached EOF. Software decode returned eight frames with exact center luma `32,32,208,208,32,32,208,208`. Neither software run used an AMD or Intel encoder.

## D3D11 surface and hardware modes

Build and compare the surface proof's C layout against its Rust prefixes before running it. The C layout check covers the 12 fields used to pass a D3D11 device and obtain or read a frame. The encoder-specific offsets are generated separately by the build.

```powershell
$env:PIULINK_FRAME_PROBE_SDK = $sdk
$env:PIULINK_FRAME_PROBE_CC = $ucrtGcc
cargo build --offline --locked --release
& $ucrtGcc -std=c11 -O2 -static -I "$env:PIULINK_FRAME_PROBE_SDK/include" layout.c -o layout.exe
$env:Path = "$stagedHostCodecs;" + [Environment]::SystemDirectory
$probe = Resolve-Path 'target/release/piulink-d3d11-frame-probe.exe'
Compare-Object (& .\layout.exe) (& $probe --abi) -SyncWindow 0
& $probe --inventory
```

For the probe built against the shipped 8.1.2 SDK, copy only its executable to the guest input directory. The guest reuses its installed codecs.

```powershell
Set-Location -LiteralPath 'C:\PiuLinkQA\Input'
[IO.Directory]::SetCurrentDirectory('C:\PiuLinkQA\Input')
$codec = Join-Path $env:ProgramFiles 'ATIPiu Labs\PiuLink Host\engine\codecs'
$env:Path = $codec + ';' + [Environment]::SystemDirectory
& '.\piulink-d3d11-frame-probe.exe' --surface
exit $LASTEXITCODE
```

The surface test gives FFmpeg an additional COM reference to an existing Rust-owned D3D11 device. FFmpeg allocates two NV12 hardware AVFrames in an array texture. Rust copies a different synthetic GPU texture into each frame's subresource. Both frames remain alive during readback and must return the two distinct luma values, 32 and 208.

For the alternate SDK, keep the separately staged vendor codec closure in the audit path and run its matching probe. Set the guest PATH to those DLLs for the invocation. Run one explicit requested adapter per backend.

```powershell
& $vendorProbe --encode d3d11-amf 'C:\PiuLinkQA\Results\amf-adapter.h264' $amdAdapterIndex
& $vendorProbe --encode d3d11-qsv 'C:\PiuLinkQA\Results\qsv-adapter.h264' $intelAdapterIndex
```

The Rust worker checks encoder registration, device type, hardware frame format and actual adapter vendor before attempting encoding. AMD uses the Rust-owned D3D11 device and the same NV12 hardware frame pool in both AVCodecContext and AVFrame. QSV enables and verifies D3D11 multithread protection, derives the QSV hardware device, allocates a QSV frame and maps it to a writable D3D11 view. Frames and views retain their device and texture references through submission. The encoder and packet handles release their SDK resources through Rust ownership.

A missing encoder, missing device type, missing advertised hardware-frame format, absent adapter or wrong vendor exits as a typed unavailable result with code 2. Actual H.264 AMF and QSV driver encoding and decoded frame acceptance are still pending.

## Host integration point

The current `native_stream.rs` already opens WGC or Desktop Duplication on the selected DXGI adapter, optionally reads shared D3D11 textures under a keyed mutex, and renders into a private NVENC texture. The first new worker can reuse the capture input and GPU conversion boundary. Keep the converter's existing single-texture output and copy to each libavcodec-owned texture subresource on the GPU. A shared capture slot only remains locked until GPU conversion, leaving codec submission and driver-owned AVFrames outside that lock.

After the scratch worker is validated, add its explicit hardware-backed source near the existing native branch in `media.rs::Capture::spawn`. Keep the NVENC command line and current CPU-backed FFmpeg routes intact. Use the existing `PLFRAME` metadata and packet channel, preserve first-frame deadlines, and fall back if the hardware branch cannot initialize or emit usable output. Require AMD for capture-bound AMF and Intel for capture-bound QSV. This vendor match belongs at the new same-device hardware entry, leaving CPU-backed cross-adapter fallback available. Direct RefPicInvalidation and dynamic bitrate equivalence are separate work after this H.264 frame proof.
