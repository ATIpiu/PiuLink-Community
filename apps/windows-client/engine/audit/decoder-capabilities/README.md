# Windows decoder recovery capabilities

The Windows Qt client advertises the selected decoder's recovery capabilities when Session sets its Moonlight video callbacks. The same Rust software slice policy now supplies the advertised CPU slice count and the FFmpeg decode worker count. The native adapter obtains the renderer capabilities, Qt environment override and CPU count, and configures the FFmpeg context.

Software decoders retain backend capabilities and advertise HEVC and AV1 reference frame invalidation. FFmpeg hwaccel keeps the renderer's flags. For hardware decoders outside hwaccel, the codec-name table in the original only sets a capability for hevc_nvv4l2. Rust implements that same case-sensitive exception. Every branch sets CAPABILITY_PULL_RENDERER, including an explicit override of zero. The shipping C++ code checks the numeric protocol constants at compile time.

## Verification

RustAnything 5.0.2 recorded and replayed 312 cases on Windows x64. The MSVC reference uses the original FFmpegVideoDecoder::getDecoderCapabilities and thread-configuration block from Moonlight Qt f786e94c7b2f943e24e65d7d74deb539b827fc84, with the protocol constants extracted from moonlight-common-c 8599b6042a4ba27749b0f94134dd614b4328a9bc. The candidate applies the normal Windows patch chain through 0028 and calls the compiled Rust functions. Both use real Qt environment-variable parsing. The renderer, FFmpeg context and CPU count are supplied by the test driver.

All cases matched on the advertised capability mask, FFmpeg thread type and count, calls to read the renderer capability mask, and CPU count queries. Coverage includes disabled, invalid and negative overrides, high renderer bits, all three decoder classes, software slice saturation, every named codec in the original table, a case mismatch and an unknown codec.

~~~powershell
python verify.py --source <moonlight-qt> --rustc <rustc.exe> --qt <Qt-6.7.3-msvc2019_64> --vcvars <vcvarsall.bat> --rust-anything <rust-anything.exe> --output <scratch>
~~~

The ordinary Windows x64 build compiled the FFmpeg object with both external Rust calls and linked both into the PE export table. The candidate receiver SHA-256 was 410B509B74C63051D4DF4564935C27061014D787C8A2F6A755FD73602339AAE9. The differential checks capability negotiation and thread setup. It does not measure codec throughput or sustained packet-loss recovery on a physical GPU.

## Paired desktop playback in Windows Sandbox

The installed suite 0.2.185.79 Rust Host (0.2.254) served its original paired Qt identity. The .62 EXE ran from a temporary copy of the installed runtime. Each 1280×720, 30 FPS, 6 Mbps SDR session showed two changing desktop colors inside the receiver, completed a normal close on its visible SDL window, exited with code zero and returned its authenticated Host to zero streams. The original server certificate and client pairing still matched at the end of each run.

| Actual codec and decoder | First positive FPS sample | Receiver pixels matching successive colors | Window gone ms | Authenticated Host idle ms | Qt exited ms |
| --- | ---: | --- | ---: | ---: | ---: |
| H.264, D3D11VA | 29.952 | 321 / 256 | 134 | 668 | 797 |
| H.264, FFmpeg software | 21.505 | 406 / 256 | 396 | 751 | 877 |
| HEVC, FFmpeg software | 10.989 | 406 / 256 | 360 | 625 | 783 |
| HEVC, D3D11VA, five additional telemetry samples | 30.039 | 462 / 256 | 62 | 373 | 556 |
| HEVC, FFmpeg software, five additional telemetry samples | 21.912 | 407 / 256 | 386 | 693 | 848 |

Both software codecs logged four encoder slices. The five later HEVC samples measured 29.940–30.156 FPS with D3D11VA and 29.762–30.244 FPS in software. The close clock starts when the fixture requests a normal close of the verified stream window and polls the process, the visible window and authenticated Host state at 20 ms intervals. These guest loopback samples cover decoded desktop playback and connection release. Packet loss and physical LAN performance were outside these trials.
