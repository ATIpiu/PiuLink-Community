# Direct Windows NVENC rate changes

The Windows Host prefers a D3D11 NVENC session for Windows Graphics Capture and the FP16 DXGI capture path. The Rust capture helper renders the negotiated SDR luma and chroma into the two planes of one NV12 texture on the capture device. The NVIDIA driver reads that registered texture. The existing external encoders remain available when native capture or initialization fails. The direct path currently covers eight-bit SDR H.264, HEVC and AV1.

The Host submits a bitrate request on the existing control pipe. The helper calls nvEncReconfigureEncoder between pictures, preserves the codec configuration, scales VBV with the target, resets rate control and requests an IDR. The Host acknowledges the request after sending the corresponding picture. A driver rejection preserves the last accepted configuration. An unresponsive encoder loses its pending request and is replaced using the last confirmed settings. A normal client keyframe request forces IDR on the same encoder.

## RustAnything and driver verification

Run verify.py with --source pointing to the patched Sunshine tree, --headers pointing to the directory containing nvEncodeAPI.h, and --cxx, --cargo, --rust-anything and --output pointing to the local tools and scratch directory. The Windows GPU must support NVENC SDK 13.0 and the tested codecs. The example and the shipping helper call the same Rust encoder code.

The .21 final link uses the nvenc_base.cpp object from the capture-encode-rust build. Its retained source and the device-access overlay contain the same apply_bitrate body. The recorder compiles this original nvenc_base::apply_bitrate body against the NVIDIA SDK header. Its test driver observes the reset and force-IDR flags and can decline a request. The Rust replay opens an actual D3D11 encoder session, encodes an initial picture, submits a change, verifies that another nonempty access unit is available and retries at 6 Mbps. A deliberately invalid reinitialization width exercises an actual NVIDIA driver refusal. Each case compares the result, saved bitrate, VBV and the presence of an IDR on successful submission. The driver can emit an IDR even after declining a request. The comparison makes no prediction about the picture type after rejection.

All 24 cases matched across H.264, HEVC and AV1. The 64 previously recorded shader cases also matched when the replay read the same planar NV12 target used by NVENC. Set PIULINK_AUDIT_NV12=1 when running the dxgi-sdr-replay example to select that target.

The initial .34 hardware test found that H.264 omitted max_dec_frame_buffering. Suite .35 sets the original VUI restriction and chroma-location fields. The real SPS reports both max_num_ref_frames and max_dec_frame_buffering as 1 for a one-picture request and 3 for a three-picture request. All five Windows media hardware regression tests passed, including decoding through the compatibility path after native capture failure.

## Live measurements

With the installed Windows receiver and its original pairing on an isolated loopback Host, the .35 H.264 encoder remained in one process through requests for 2.3, 10, 150.001, 5.3 and 9 Mbps. The out-of-range request received zero and the other four received the requested target. In the matched .33 run the four successful changes replaced the encoder process. Across the five observation windows the largest gap between sampled receiver color changes was 75.2 ms for .35 and 50.3 ms for .33. Sampling a desktop marker is sensitive to source updates and polling. These runs establish successful in-place reconfiguration and do not establish a reduction in visible transition delay.

On .34 an isolated HEVC and AV1 Host also recovered when its active capture/encoder worker was stopped. The existing stream displayed a changed color after 0.406 and 0.391 seconds respectively. Both replacements opened at the confirmed 5.6 Mbps and then accepted 8.9 Mbps. The ordinary paired Windows client streamed from the installed .34 Host over Ethernet and switched 720p30 to 1080p60 and back. None of the 280 gray-tile samples crossed the error threshold of 22 levels.

## Installed suite .35

The Windows suite upgraded to 0.2.185.35 (Host 0.2.212, Client 0.2.72). The seven existing pairings and host identity survived. The installed Host engine and native GPU helper matched the tested build. The Rust service was running, with the Sunshine service and its old executable absent.

The original paired Windows client opened the installed Host through its normal LAN endpoint, with a one-session approval. Its H.264 desktop switched from 1280×720/30 to 1920×1080/60 and back on the same display lease. The largest gray-level difference across 280 received tile centers was one.

M367FC rendered 3840×2160 from the original saved LAN card after 1.171 s and after reconnecting in 1.039 s. The .35 motion sample averaged 58.04 fps with a 25.02 ms P95 frame interval, versus 58.05 fps and 25.01 ms on the installed .33 baseline in the same test. The eight grayscale patches were within one level on both versions. All 420 tile-center samples on the .35 tablet matched. These short SDR desktop tests leave HDR output, prolonged application motion, content-adaptive rate changes, and selective reference invalidation open.
