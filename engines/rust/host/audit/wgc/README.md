# Windows Graphics Capture

Rust opens a WinRT capture session on the selected DXGI adapter and monitor. The capture pool provides BGRA surfaces for SDR and FP16 surfaces for HDR to the existing D3D11 converter and NVENC encoder. The capture callback signals the encoder worker, which uses the most recent available frame. Closing or resizing the output stops the worker so the Host can recover through its normal capture replacement path.

Startup waits up to two seconds for the first actual desktop frame. Once streaming, a Windows event wakes the worker when WGC delivers or closes a frame stream. A high-resolution timer limits that wait to the next negotiated frame deadline. A stationary desktop reuses the last converted surface at the deadline. The Host sends the display's HDR metadata as soon as the control peer and video endpoint are accepted, before starting the encoder. A live display change publishes new metadata when the new capture is ready.

## RustAnything differential

```powershell
cargo build --locked --release --example wgc-replay
python audit/wgc/verify.py --source $sunshine --cxx $cxx --candidate $candidate --rust-anything $rustAnything --output $scratch --outputs 0 1
```

The script compiles the retained PiuLink Sunshine `wgc_capture_t` from `src/platform/windows/display_wgc.cpp` and its declaration. The reference and candidate call the real Windows SDK on the active desktop. Both displays return matching texture dimensions and DXGI formats for SDR and HDR. An invalid monitor is rejected, and reopening a real monitor in the same process succeeds. All 12 cases matched on a 3840×2160 primary and 2560×1440 secondary monitor. The trace contains dimensions and format codes and captures no pixel data.

## GPU and receiver results

On a stationary 4K desktop, the native worker answered six IDR requests in 14–37 ms. Three used SDR HEVC and three used HDR AV1. The installed .40 worker returned four IDRs in 7–163 ms, with two requests exceeding the 300 ms observation window.

The previously paired Windows receiver played HEVC Main 10 in an isolated session with the staged engine. That session switched from the primary HDR monitor to an SDR monitor and back, recovered after the GPU worker was terminated, then returned to idle when the receiver disconnected.

Suite 0.2.185.41 upgraded the local Host to 0.2.218 and preserved all eight pairings and the Host identity. The Rust service was running, with Sunshine uninstalled. The M367FC tablet's previously paired LAN card rendered 3840×2160 AV1 HDR on all five attempts. From tap to first rendered frame the times were 1.332, 1.217, 1.153, 1.137, and 1.222 seconds. The Android compositor reported BT.2020 PQ in all five trials. The existing client reconfigured its decoder, then displayed a first frame in 96–137 ms.

During a 60-second moving-photo workload at a negotiated 4K60 HDR, the tablet display averaged 58.37 presentations per second with a 25.01 ms P95 interval. A separate 12-second trace retained a 3.69-second buffer-history window for the video surface, with 212 unique buffers at 57.16 per second and a 25.06 ms P95 interval. Both sessions returned to idle after disconnect.

## Cursor visibility

The Rust worker applies the Host's current cursor setting before starting WGC and updates live sessions through the Windows cursor-capture property. The native NVENC and raw capture worker paths both carry the setting. Desktop Duplication regenerates the cached image when the cursor visibility changes, and GDI draws its cursor only while enabled. [Windows Graphics Capture cursor property](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.iscursorcaptureenabled)

RustAnything replay passed all 16 Windows SDK cases. Four new cases on two outputs at SDR and HDR read back hidden, hidden and visible from both the original Sunshine setter and the Rust setter.

On the Windows desktop, each raw worker started with the cursor hidden. With the mouse held still over a uniform chart, WGC changed 173 cursor pixels, Desktop Duplication changed 70 and GDI changed 243. Hiding the cursor again returned every sampled pixel to its initial value. The numbers refer to each worker's sampled output and frame size. The Windows receiver session independently confirmed delivery of both toggle commands and a primary-to-secondary-to-primary monitor switch. [Host shortcuts](../input-policy/README.md#windows-切屏和光标快捷键)

## Recovery after capture output changes

After the first frame, a display with a unique persistent identity stays bound to that identity. A failed worker opens a fresh DXGI factory and resolves the original display again. The media thread verifies the mapping before sending the replacement keyframe. It ends the session if the output stays unavailable for eight seconds.

RustAnything matched 52 prepared-display selection cases against the PiuLink-patched Sunshine reference. Another 11 checks covered stale factories, ambiguous identities, and output changes between enumerations.

The original paired Windows client streamed HEVC from an isolated Host. Terminating the WGC worker restored the same stream in 297 ms. With a stale cached ordinal and two injected missing-display lookups, it recovered in 907 ms. Both attempts used one RTSP PLAY, rendered a new test color at about 60 FPS, and returned to idle after disconnect. A separate trial kept the bound display unavailable throughout the recovery window. The Host rejected 26 lookups and ended the session. Physical monitor hotplug remains to be tested.
