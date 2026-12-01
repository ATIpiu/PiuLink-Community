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

## Same-device NV12 handover

`src/handover.rs` accepts the converter's already rendered D3D11 NV12 texture and array index. It derives the immediate context from that texture's device. Input validation runs before acquiring a hardware frame. A fresh FFmpeg frame supplies the destination texture and array index. QSV uses a writable mapped D3D11 view of the QSV input frame. The helper checks the COM device identity and permits only a full, single-mip, non-multisampled copy of identical NV12 dimensions. It releases a failed allocation or mapping through the existing Rust frame owner. A successful handover retains the hardware frame and the optional mapped view through codec submission. The handover itself does not map pixels to CPU memory.

Run `--handover` in the same guest and matching codec PATH as `--surface`. This mode needs libavutil's generic D3D11VA support. It does not require an AMD or Intel encoder.

```powershell
& '.\piulink-d3d11-frame-probe.exe' --handover
```

The test reuses one source texture. It uses `av_frame_ref` to hold the first destination as a downstream consumer would while it overwrites the source and copies the second image. A third frame fails until the downstream reference is released. Then the slot can be reused. Other checks cover a different COM device, wrong source geometry, bad array index and a deliberately padded destination. After releasing the Rust pool and device owners, live AVFrames must still read back as luma 208 and 112.

Expected exit 0 and output `status=passed handover=nv12 retained_luma=32,208 recycled_luma=112 pool_capacity=2 source_rejections=3 destination_rejections=1`. The offline unit test checks NV12 shape and index validation. Software control and decode passed after this change with both SDKs. The actual AMD and Intel encoder paths remain separate from this frame-pool test.

Windows Sandbox with suite 0.2.185.72 returned exit 0 and the exact expected output for both the installed .102 DLLs and the isolated vendor .101 DLLs. The fixture recorded retained luma 32 and 208, recycled luma 112, capacity two, three source rejections and one destination rejection in both runs. The two probe SHA-256 values were `B10431E42A066B2A7C5DC4515E5A225DEFF74C2B8736278C9D1A4E7413B8C7A2` and `E6EAF1D49448F5273E5D52D013254AB9BCA63302586DAE0A314F75266DE26FA1` respectively.

For the alternate SDK, keep the separately staged vendor codec closure in the audit path and run its matching probe. Set the guest PATH to those DLLs for the invocation. Run one explicit requested adapter per backend.

```powershell
& $vendorProbe --encode d3d11-amf 'C:\PiuLinkQA\Results\amf-adapter.h264' $amdAdapterIndex
& $vendorProbe --encode d3d11-qsv 'C:\PiuLinkQA\Results\qsv-adapter.h264' $intelAdapterIndex
```

The Rust worker checks encoder registration, device type, hardware frame format and actual adapter vendor before attempting encoding. AMD uses the Rust-owned D3D11 device and the same NV12 hardware frame pool in both AVCodecContext and AVFrame. QSV enables and verifies D3D11 multithread protection, derives the QSV hardware device, allocates a QSV frame and maps it to a writable D3D11 view. Frames and views retain their device and texture references through submission. The encoder and packet handles release their SDK resources through Rust ownership.

A missing encoder, missing device type, missing advertised hardware-frame format, absent adapter or wrong vendor exits as a typed unavailable result with code 2. Actual H.264 AMF and QSV driver encoding and decoded frame acceptance are still pending.

## Production FFmpeg hardware input

The Host capability probe now uploads NV12 or P010 on a matching DXGI vendor and requires FFmpeg to emit a compressed packet for the requested codec and bit depth. WGC and Desktop Duplication prefer that tested input. AMF receives D3D11 frames. QSV receives QSV frames on a device derived from Intel D3D11. If initialization or the first frame fails at the requested resolution, the Host retries the ordinary raw-frame encoder. The Host retains the selected input for IDR restarts. Planar 4:4:4 and GDI continue through their existing paths.

The capture helper writes converted pixels through a CPU pipe. This change covers the upload into the encoder's hardware frame pool. Direct transfer of the capture texture to the AMF/QSV device, driver-specific frame pool flags, and zero-copy capture still need implementation and driver testing. The suite 0.2.185.78 codec bundle lacks AMF/QSV registrations. Actual AMF/QSV acceptance requires both an enabled FFmpeg build and a matching GPU.

On the RTX 5090 D, two offscreen 320×240 NV12 frames and two P010 frames survived D3D11 upload and download byte-for-byte, including both chroma planes' interleaved samples. The control run used this release's NVIDIA HEVC encoder with the production AMF upload graph and an explicit substitution of the adapter vendor and encoder. Strict software decode returned two native-format pictures per stream. The luma markers were 36 and 192 in 8-bit YUV420 and 144 and 768 in 10-bit YUV420. The vendor-enabled FFmpeg rejected the four unchanged AMD and Intel requests at adapter discovery. No vendor bitstream was produced. These controls used synthetic frames and did not capture the desktop or start a Host service.

`verify-vendor-input.py` reads the platform format initializers from Sunshine commit `14ffa6fdaa53f7b51512be2b3d24f3939695403c`. RustAnything 5.0.2 recorded and replayed four rows covering both vendors and both 4:2:0 bit depths. It compares the original base and derived device names and both frame formats with the actual production FFmpeg arguments. To repeat, supply the pinned repository, C++ and Rust compilers, RustAnything and a scratch output directory. The script prints the directory containing the candidate and replay.

```powershell
python verify-vendor-input.py --sunshine $sunshine --cxx $cxx --rustc $rustc --rust-anything $tool --output $work
python verify-offscreen-upload.py --candidate "$replay/candidate.exe" --ffmpeg $suiteFfmpeg --vendor-ffmpeg $vendorFfmpeg --output $results
```

For an AMD or Intel machine, pass `--require-vendor amf` or `--require-vendor qsv`. An optional D3D11 control encoder can be selected with `--control-vendor` and `--control-encoder`. Use `--skip-control` on a machine without this control. The script fails on any required vendor error and checks both decoded depths. An optional vendor is skipped only when FFmpeg reports its specific adapter is absent. Control and vendor outcomes are recorded separately in `receipt.json`.

## Remaining native capture handover

The current `native_stream.rs` already opens WGC or Desktop Duplication on the selected DXGI adapter, optionally reads shared D3D11 textures under a keyed mutex, and renders into a private NVENC texture. The new worker can reuse the capture input and GPU conversion boundary. Give the handover the converter's private NV12 texture after the render call has returned. A shared capture slot only remains locked until GPU conversion, leaving hardware-frame allocation, copy and codec submission outside that lock. Queue the producer, copy and next reuse on the same immediate context. The first slice accepts identical NV12 dimensions. If a driver pads its encoder texture, report the mismatch and use the existing fallback until a padded conversion path is verified.

After the scratch worker is validated, add its explicit hardware-backed source near the existing native branch in `media.rs::Capture::spawn`. Keep the NVENC command line and current CPU-backed FFmpeg routes intact. Use the existing `PLFRAME` metadata and packet channel, preserve first-frame deadlines, and fall back if the hardware branch cannot initialize or emit usable output. Require AMD for capture-bound AMF and Intel for capture-bound QSV. This vendor match belongs at the new same-device hardware entry, leaving CPU-backed cross-adapter fallback available. Direct RefPicInvalidation and dynamic bitrate equivalence are separate work after this H.264 frame proof.
