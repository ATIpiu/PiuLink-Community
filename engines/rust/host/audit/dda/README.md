# Windows Desktop Duplication

The Windows Host uses Rust to open a DXGI duplication session on the selected adapter. The worker requests an FP16 surface for an HDR desktop and a BGRA surface for an SDR desktop. It creates the session and reads physical monitor bounds in a per-monitor DPI context. The worker reports timeouts separately from a lost or changed output so the Host can replace the capture process. The same capture path also supplies raw NV12 to the compatibility encoder.

Each desktop update is kept without the hardware pointer. A pointer-only update is drawn onto a copy, using DXGI position and shape metadata, so the previous pointer position is restored from the clean desktop. The D3D11 blend pipeline supports color cursors and separate alpha and invert masks for monochrome and masked-color cursors. The cursor viewport and inverse desktop rotation match the retained Sunshine shaders. HDR pointer white targets 300 nits, as in the original Host.

## RustAnything differential

```powershell
cargo build --locked --release --example dda-cursor-replay
python audit/dda/verify.py --source $sunshine --cxx $cxx --candidate $candidate --rust-anything $rustAnything --output $scratch
```

The recorder compiles the retained Sunshine `make_cursor_alpha_image`, `make_cursor_xor_image` and `gpu_cursor_t` from `display_vram.cpp` and `display.h`. The 144 cases compare mask pixels and viewport coordinates for the three pointer formats, every rotation, several shapes and positions along the screen edges. All 144 matched. Rust honors the supplied row pitch for monochrome shapes that do not finish on a byte boundary and rejects truncated masks and invalid masked-color alpha.

## Physical Windows tests

- Captured a controlled gray chart on the physical 3840×2160 HDR display through the previous and new raw NV12 desktop workers. Each worker returned the same eight luma levels, `16, 30, 44, 70, 125, 181, 218, 235`. Moving the real Windows pointer between two positions changed 157 luma pixels at each end in each worker. The region it left returned to the underlying chart without residue.
- Changed the physical secondary monitor from 2560×1440 landscape to 1440×2560 portrait. The active Rust worker reported that the desktop was lost. After opening the rotated monitor, the new worker captured the four test quadrants in their correct positions. The test restored the original 180 Hz landscape mode and desktop position.
- In a stationary 4K desktop workload, six keyframe requests across SDR HEVC and HDR AV1 returned in 10–47 ms.
- The originally paired Windows receiver used the staged engine over an isolated port. One HEVC Main 10 session switched HDR → SDR → HDR, recovered after its capture worker was terminated, and returned to idle after disconnect.

Suite 0.2.185.42 upgraded the installed Host to 0.2.219 and retained eight pairings and the Host identity. The installed Rust service ran with Sunshine uninstalled. The M367FC tablet first rendered the 2560×1440 SDR secondary monitor through DDA in 1.204 seconds. In the next two runs, its original LAN card rendered the 3840×2160 HDR primary monitor in 0.946 and 1.000 seconds. Both primary-monitor sessions used AV1 Main 10, and the tablet compositor reported BT.2020 PQ.

The paired tablet displayed a rising gray chart followed by the same chart in reverse while using DDA and WGC on the same HDR display. Both paths produced the same eight median luma values in each direction. The P95 to P5 spread within each stripe was at most one 8-bit level. The chart exercise covers exposure and residual blocks in those samples.

The first DDA motion test produced 45.95 video-layer buffers per second at a negotiated 4K60. A host-only repeat on the same moving scene measured 47.87 frames per second for DDA and 58.30 for WGC. Moving the next capture and conversion ahead of the pacing wait lets that work use the remaining time in the negotiated period. With that change, both workers produced 450 frames in the same 7.5-second 4K HDR AV1 measurement. DDA P95 frame interval was 17.61 ms.

### Stationary desktop cadence

The negotiated rate is the default output cadence for NVENC. WGC waits for a frame event or that deadline. Desktop Duplication polls two milliseconds before the deadline to allow for conversion. The same Windows high-resolution timer schedules both paths. If the display supplies no new frame, the worker encodes the previous surface. Compatibility captures using the raw D3D11 pipeline also use these waits.

```powershell
python audit/dda/cadence.py $priorWorker $candidateWorker $jsonReport --index 1 --point -1280 1099
```

The side-by-side run used 720p HEVC at 60 FPS and 8 Mbps on the same secondary monitor. The stationary WGC result went from 21.41 to 60.00 FPS and P95 from 47.74 to 17.06 ms. Stationary DDA went from 22.12 to 60.00 FPS and P95 from 47.37 to 17.03 ms. Both sources still encoded about 60 FPS on the moving scene.

Three isolated loopback sessions used the previous Windows pairing. WGC received 60.1 FPS and rendered 59.9 FPS in both trials. Desktop Duplication received 60.4 FPS and rendered 59.9 FPS. All three had zero reported network drops, displayed the desktop and disconnected normally. The WGC RustAnything SDK replay matched all 12 start, reject and reopen cases.

Suite 0.2.185.43 upgraded the installed Host to 0.2.220 and preserved the same eight pairings. The previously paired Windows receiver repeated the monitor-switch and worker-recovery test. The tablet used DDA to render the 4K HDR desktop in 0.917 and 1.047 seconds on the original LAN card. The updated worker also answered six stationary-desktop keyframe requests in 9–31 ms.

The updated DDA motion trial ran for 12 seconds at 4K60 HDR. The retained 3.55-second video-layer window contained 214 distinct buffers, or 60.06 per second, with a 25.08 ms P95 interval and a 33.33 ms maximum. The tablet's rising and falling gray charts reproduced the previous DDA luma values and matched WGC on the same display. The temporary capture setting was restored. The Host returned to zero active streams and applications with no pending display recovery.

### Adapter selection and display wake

The Rust Host enumerates attached DXGI outputs on all adapters. It applies the optional Sunshine
`adapter_name` when opening capture, applying display remapping or replacing capture during a
session. Saved display IDs resolve through the Win32 display name. WGC and Desktop Duplication
workers reopen the selected ordinal and verify its monitor handle before taking frames.

If initial capture finds no match, it requests a display wake and retries once after 500 ms.
The capture worker holds its Windows display-required request on the capture thread and releases
it when the capture exits. RustAnything matched 75 synthetic selection, wake and release traces
against the original filter and power calls. The reference treats the fixture outputs as capturable.
On Windows, a thread test confirmed the display-required flag was cleared after release, and the
worker reopened both attached monitor handles while rejecting a mismatched handle.

The original Windows pairing played three 720p60 HEVC sessions on the candidate Host with the
physical adapter configured by name. WGC and DDA each opened the first enumerated monitor, and
selecting a named second output in the configuration opened the other monitor with WGC. All
three rendered at 60.1 FPS and decoded both stereo markers. A configured name with no matching
adapter produced no video and the Host returned to idle. Both monitors were on one RTX 5090 D.
Physical capture across separate GPUs, an actual asleep display, and the original duplication
preflight fallback sequence remain open.

## GPU scheduling and capture recovery

The Rust WGC and Desktop Duplication workers read HAGS status from the selected
adapter and request D3DKMT process priority, DXGI GPU thread priority and a
one-frame DXGI queue. On NVIDIA, enabled HAGS uses high priority by default.
With unknown HAGS status Rust always uses high priority. Administrators can use
`nvenc_realtime_hags` to restore realtime priority when HAGS is confirmed enabled.
RustAnything matched 24 known-state scheduling and DXGI factory freshness
traces and separately checked the intentional unknown-state behavior.

Direct probes on the RTX 5090 D observed enabled HAGS, a successful high-priority
request and a one-frame latency setting for both capture paths. Paired Windows
loopback rendered HEVC 720p60 at 60.0 FPS with WGC and 60.1 FPS with Desktop
Duplication. Terminating the isolated WGC capture worker during the stream
caused the Host to replace it. The same client session returned to 59.94 FPS
and decoded both stereo channels. This exercises the worker failure path.
Physical DXGI topology changes and cross-GPU recovery remain open.

The Rust waitable timer preserves the original five-second wait limit. Past
deadlines and longer waits return immediately. A remaining duration of exactly
five seconds is allowed. RustAnything compared the extracted Sunshine timer
function for seven boundary inputs, including the 100 ns timer resolution.
The Windows timer tests verified both an immediate over-limit return and a
short actual wait. With this build the paired receiver .44 rendered WGC
HEVC 720p60 at 60.1 FPS, decoded both stereo markers and returned to idle.

## Acquisition and release results

Rust reads the raw DXGI results for frame acquisition and release. Only
`S_OK` acquires ownership of a frame. Timeout leaves the existing capture
open. Access loss, access denial, and the original abandoned-wait status
are classified as requiring reopening. Release clears ownership before
handling the result, including an already released frame. Other errors
still enter the Host's bounded worker-failure recovery.

RustAnything compiled the two pinned Sunshine functions and compared 256
traces against the Rust classification. The traces include call order,
whether a frame was owned, an already-released warning, and the distinction
between timeout, reopening and failure. The Windows .44 receiver continued
its paired session after the isolated Desktop Duplication worker was
terminated. It reached 59.98 FPS again and decoded both stereo markers.

On a physical secondary display, switching to portrait invalidated the
capture and the new worker rendered all four chart quadrants in the correct
orientation. The previous helper and candidate returned the same four
luma values `16, 46, 92, 137` in that Windows display configuration. Both runs
restored 2560×1440 at 180 Hz and the original monitor position. The candidate
observed the stale factory during the physical change. The rare SDK status
values were covered through replay.

## Duplication format negotiation

The Rust worker supplies the SDR BGRA, BGRX and RGBA formats in the
pinned order, filtered to the formats the selected D3D11 device can
sample and blend. The scRGB path requires an FP16 surface so the
linear-color conversion can use the original precision. The worker
learns the actual format from the first desktop texture and reopens if
the dimensions or format subsequently change.

The modern DXGI interface gets two attempts with a 200 ms pause between
them. The worker uses the legacy BGRA interface only when DXGI 1.5 is
unavailable and the BGRA path is supported. It omits the original's
trailing wait after the second failure. RustAnything matched 112
attempt and compatibility traces from the original initialization block
on the common SDR cases. No compatible format, first and second attempt
success, both attempts failing, and a missing legacy interface were
included.

RTX 5090 D offscreen tests created render targets from all three SDR
formats. Real shader conversion of the black, red, green and white
quadrants yielded byte-identical NV12 output. The paired Windows .45 build
also streamed via the native Desktop Duplication path from the secondary
SDR monitor at 60.2 FPS with both stereo markers.

## Capture thread desktop

The Rust capture worker follows the Windows input desktop before creating
its D3D device and checks again before retrying duplication. It restores
the previous thread desktop after releasing the capture objects. The
worker requests only the desktop rights required for this binding and
releases an opened handle immediately if Windows refuses the switch.

RustAnything matched eight original and Rust SDK outcome traces. Two
tests using Win32 desktops verified thread restoration and the handle
release path when the worker already owns a window. An original Windows
pairing then streamed from the secondary SDR monitor with the .47 receiver
at 60.1 FPS and received both stereo markers. Synchronization at the input
injection call sites is tracked separately. Secure desktop capture was not
part of these trials.

## RAM capture rows, desktop updates and blank images

Pinned Sunshine `14ffa6f` allocates an image descriptor with the display width and height. Its first completion allocates CPU storage, choosing a new buffer if the mapped row pitch changes. With an unknown capture format a real completion fails. The Windows Rust worker instead creates a conversion plane of known dimensions and format and maps its D3D11 staging resource for each read. Each map uses its own driver-reported pitch. Only the visible bytes in each row enter the encoder pipe. Null storage, short pitches, zero geometry and size overflow fail before any read. This also avoids referencing uninitialized padding at the end of the last mapped row.

On Desktop Duplication the original recognizes a desktop update when either `AccumulatedFrames` is nonzero or `LastPresentTime` is nonzero. The Rust worker now accepts both signals, including a real first image with a zero presentation timestamp. If the duplication is lost before an image arrives, it releases the old owner, checks that the selected DXGI factory is still current and reopens that output once. Reopening uses the first request's deadline. Other errors and persistent loss end the attempt. A pointer-only notification with no prior desktop image still waits for an actual desktop texture.

Release Sunshine can clear the entire dummy CPU buffer, including its padding, and preconvert that black image to keep a viewer alive when capture has supplied no frame. The Rust capture worker requires an actual desktop image before its first encode. Its software encoder capability probe already uses a synthetic black source. Sending live black keepalive frames during a pre-first-frame capture timeout remains a behavioral difference.

~~~powershell
python audit/dda/verify_ram.py --source $sunshine --cxx $cxx --rustc $rustc --rust-anything $rustAnything --output $scratch
~~~

RustAnything matched 24 image-layout cases and 12 desktop-update cases. The image cases compare visible bytes for tightly packed and padded stride, including repeated larger and smaller pitches at 4 and 8 bytes per pixel. Four independent assertions on the original binary confirmed dummy clearing with fresh and reused buffers and unknown-format rejection. The deferred and failed startup paths use a direct Rust test, including destruction of the old owner and enforcement of one retry.

A paired Windows Qt receiver in Windows Sandbox observed two source colors in a live WGC stream. The test killed only the scratch capture worker after the first color appeared. It then changed the source color, verified that a different PID used the same WGC backend, and sampled the changed pixels inside the same receiver window. On the final build the new marker was visible within 519 ms; the receiver matched 305 pixels. Disconnect and reconnect with the same pairing produced 256 matching pixels in the new viewer. The respective close-to-window-gone times were 103/96 ms, close-to-Host-idle 350/346 ms, and close-to-Qt-process-exit 523/507 ms.

Forcing Desktop Duplication on this Sandbox target produced DXGI_ERROR_ACCESS_LOST on both builds. The new build reopened the duplication once and the second acquisition also lost access. RTSP reached PLAY but no receiver marker was observed. The Sandbox has one virtual monitor; changing physical outputs and validating DDA recovery on the revised binary still require a separate hardware trial. See [sanitized Windows captures](windows-ram-capture.json).

The same guest then used its normal automatic capture, encoder and output selection, with all three settings omitted. The active worker command lines identified WGC on both the initial stream and the reconnect. The receiver matched 321 pixels for each of two source colors and 305 pixels on reconnect, with the first visible markers at 3.837 s and 3.726 s. Automatic selection tries WGC first. If WGC fails it can advance to Desktop Duplication, followed by GDI when the negotiated mode supports that path. Explicit `capture=ddx` selects only Desktop Duplication. The automatic trace reached WGC on its first choice and therefore did not encounter the forced-DDX access loss.
