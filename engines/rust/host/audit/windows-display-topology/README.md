# Windows display topology calculation

The reference compiles the topology calculation directly from libdisplaydevice commit
`fe7e6a81f65deae91594702e1a185f47229745b9`. The extracted functions in
`src/windows/settings_utils.cpp:100–139,194–219,252–266` select the target and
its mirrored peers and construct the desired topology. The preparation enum
comes from the pinned `src/common/include/display_device/types.h`.

| Preparation | Original topology calculation |
| --- | --- |
| Verify | Keeps all existing groups. The caller then requires the selected device to be active. |
| Ensure active or primary | Appends an inactive target as a separate group. Primary assignment occurs later in the settings manager. |
| Only an explicit device | Returns a single group with only the requested target, even if it was mirrored. |
| Only the default display | Retains the initial primary group, with its members sorted by device ID. |

RustAnything replayed **92 of 92** cases, covering all four preparation modes
across a single display, an extended desktop, mirrors of primary or secondary
outputs, and two mirrored groups. The comparison includes the selected target,
the additional devices that share its resulting group, every topology group
in order, and whether the original settings manager captures audio context for
a removed output. With an explicit inactive target, the verify calculation preserves
the original groups. The device-membership gate in the settings manager rejects
that target afterward.

The differential fixture now compiles the same Rust policy as the Host. When
ensure_primary selects an active output, the Host translates all active source
positions to place it at the desktop origin and validates the proposed CCD
configuration. Mirrored paths with one source mode are translated once. The
existing mode journal covers the primary shift and optional resolution or
refresh changes together. It uses a temporary CCD apply and can restore the
prior coordinates after stream closure or a worker restart. The older
mode-only journal format remains readable.

The Sandbox has one active display. Two paired HEVC Main10 streams verified
automatic and explicitly configured selection of the existing primary. Neither
issued a primary write. The HDR user setting and its restoration were verified
using the Windows SDK. Closing returned to idle SDR in 1151 and 1206 ms. A
modeled three-path layout covered a shared mirror source, path reordering,
recovery journal decoding and a conflicting readback. Physical multi-output
primary switches, activating inactive devices, and exclusive topology application
still require field tests.

## CCD path selection

The path comparison compiles the original collection and selection functions
from `src/windows/win_api_utils.cpp:179–395` against Windows SDK structures.
RustAnything replayed **58 of 58** cases. The comparison checks the source
chosen per adapter, the original path priority, the packed virtual-mode indices
and active flag, and rejection of invalid or unavailable paths.

The Rust selector keys sources by the complete adapter identifier. A separate
test uses adapter IDs with high and low parts `(1, 23)` and `(12, 3)`. The
original decimal strings both resolve to `123`, causing an erroneous
source conflict. Rust produces two distinct paths.

The Sandbox SDK accepted the generated virtual-aware path in a validation call
with the display database. The supplied-config validation with unspecified modes
returned Win32 87 on that driver. This check also rejected an unknown monitor
and verified that the visible layout was identical before and afterward. The
Sandbox presented one active path.

## Native Host topology transaction

The native launch path uses the topology planner for ensure-active,
ensure-primary, and ensure-only-display. An unchanged layout proceeds directly
to mode and HDR preparation. Before a change, the Host saves the active source
and target identities, geometry and timings to a durable recovery record.
It validates the recovery request and the proposed topology before applying.
The Host checks the observed device groups after the SDK call. Disconnect,
failed launch and worker recovery restore HDR, the capture mode and the
original topology in that order. Prepared display sessions keep their existing
Windows Host route.

Exact supplied modes are preferred for recovery. The fallback uses the stored
Windows display configuration only when its routes, geometry and timings equal
the saved baseline. If Windows cannot validate recovery, the Host declines the
topology change. A mode snapshot regression covers shared mirror sources,
negative coordinates, fractional target timings and contradictory mirror data.

In the one-output Sandbox, the CCD call reapplied its existing layout. The
driver exposed a single usable mode and rejected both legacy and virtual-aware
raw supplied-mode validation with Win32 87. The database snapshot differed
from the active layout, exercising the recovery preflight rejection. A separate
process used the common recovery path to verify the still-intact baseline and
clear the journal. The paired ensure-only-display session rendered HEVC Main10
at a measured 31.778 FPS and closed to idle SDR in 1211 ms. Actual changes between
physical display layouts and restoring those layouts after disconnect or process
failure still require field tests.

## Display audio context

When the requested topology removes an active output, the Host saves the
current Windows render device for the console, multimedia and communications
roles before changing the topology. It records the fallback roles after the
change and restores the original output after the prior topology is back and
ordinary stream audio routing has been retired. Restoration applies only to
roles that still use the recorded fallback. A different user-selected device
stays in place.

The Host retries a late endpoint every two seconds for up to 15 attempts. The
journal retains unfinished recovery for the next startup. A new display audio
context supersedes the old generation, including any scheduled retries. The
Sandbox test queried one real Core Audio endpoint, verified that a missing
endpoint kept its recovery record, and checked that a stale generation could
no longer act. The paired Sandbox has one display output. Actual HDMI audio
disappearance and return after a monitor switch still require a physical test.

## Paired stream termination timings

On 2026-12-01 the current Rust Host and the installed Windows Qt viewer in
Windows Sandbox streamed 720p H.264 with WGC capture and D3D11 hardware
decoding. The test verified a visible player, positive presentation FPS, and
the exact paired Host reporting a busy session before starting the timer.
The asynchronous status probe polled at 25 ms intervals and required the same
Host identity, `SUNSHINE_SERVER_FREE`, and `currentgame=0`.

| Action | Valid trials | Viewer window gone | Host idle | Viewer process exited |
| --- | ---: | ---: | ---: | ---: |
| Ordinary player window close | 3 | 84–90 ms | 270–303 ms | 408–458 ms |
| Authenticated Qt `quit` | 3 | 1684–1981 ms | 1715–1982 ms | 2060–2416 ms |

The separate Qt command process returned success in 5053–5109 ms. Registry
profile runs that never presented a frame could not produce timing samples.
All four repeat runs used fresh portable paired profiles and completed. A
separate HEVC Main10 run took 1113 ms from player window close to viewer exit,
Host idle and restoration of the original Windows SDR setting. The guest
stream capture remained SDR for that run. These trials time the streaming
engine and viewer. The WPF shell's final confirmation and physical LAN
latency remain unmeasured for this candidate.

Three further Sandbox sessions measured the Windows client's shutdown order.
Each used a fresh registry-backed Qt pairing, a playing H.264 720p30 stream,
and the production `GameStreamSessionControl.QuitAsync` implementation. The
fixture closed the real player window, waited for process exit, then used the
session's pinned TLS control client to send one cancel and confirm the Host's
identity, pairing, FREE state and zero current game. Each cancel returned HTTP
200. The saved guest host lists were restored after each run.

| Trial | Rendered FPS | Window gone | Viewer exited | Authenticated quit alone | Close through authenticated idle |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 30.63 | 75 ms | 413 ms | 80 ms | 498 ms |
| 2 | 32.48 | 76 ms | 341 ms | 74 ms | 423 ms |
| 3 | 30.51 | 59 ms | 366 ms | 69 ms | 443 ms |

These measurements start at the viewer close request. The display companion's
lease release, invitation route cleanup, and WPF rendering of the reconnect
message still need a two-computer UI trial. The single network-disabled
Sandbox rejected its own address in the normal home flow.

Two additional batches reused one registry pairing and one running Rust Host
per batch. After each authenticated idle confirmation, the harness dispatched
the next launch in 65–98 ms. All six immediate reconnects presented their own
desktop marker in a new viewer window, with 321 matching sampled pixels per
reconnect. From previous idle confirmation to the new marker, the first three
took 3.912, 4.099 and 3.932 s. The second three took 4.150, 6.307 and 4.819 s.
On these six reconnects, the subsequent close request reached authenticated
idle in 427–525 ms. Guest device lists were restored afterward.

In the three instrumented reconnects, Qt took 0.88–1.86 s to find the saved
Host. Client initialization then took 0.70–1.12 s. The Host launch request
returned in 18–27 ms. The Rust Host measured 406–514 ms from RTSP acceptance
to its first sent video frame. The receiver's independent pixel check includes
process startup, capture, encode, transmission, decode and presentation.

Run on Windows with MSVC, the Windows SDK, Python, MSVC-target Rust and RustAnything
5.0.2. The output directory receives the C++ recording and `replay.json`.

~~~powershell
python verify.py --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
python verify.py --paths --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
~~~

## Probing an encoder with no active Windows display

At Sunshine revision `14ffa6f`, `video::probe_encoders` calls `allow_encoder_probing` before consulting even a previously chosen encoder. The Windows path uses libdisplaydevice `fe7e6a8` to query every CCD path. A known available device only has active information if its active route references a valid source mode. If the query fails or the library finds no identifiable devices, Sunshine proceeds. If it can identify devices but none has an active source mode, it stops before touching DXGI. Launch and resume repeat the check after preparing the first viewer's display; additional viewers can use the already-running encoder.

The Rust Host applies that check at startup, discovery and first-viewer launch/resume. An inactive device does not populate the negative backend capability cache. Discovery can continue with the last advertised selection. A rejected launch returns GameStream status 503; the next request reads the topology again. A viewer joining active playback keeps the existing encoder selection.

The following replay uses optimized MSVC and the original Sunshine gate, libdisplaydevice source-mode and path validation functions. All 48 gate cases and 58 existing path-selection cases matched. Inputs cover missing inventories, inactive and active devices, clones, stale or inconsistent paths, invalid or out-of-range mode indices and a valid index that refers to a target mode. The Rust backend test alternates inactive and active inventory twice and records zero backend calls for each blocked selection.

~~~powershell
python verify.py --paths --probe-sunshine $sunshine --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
~~~

A read-only Windows check found two active displays and nine eligible CCD paths. It permitted the probe without starting a GPU encoder or changing any display. No physical all-monitors-off, unplug/replug, or driver-reset streaming trial was performed.

An isolated Windows loopback Host built from `5265467812b7` exercised the paired HTTPS launch, resume, discovery and cancel handlers. Only its CCD path input and encoder backend capability calls were replaced in the scratch executable. On cold startup and again after a successful capability discovery, launch returned 503 with zero backend calls while the synthetic target was inactive. Discovery retained the last advertised HEVC capabilities. Restoring the active target yielded a 200 launch with an RTSP URL. After the unused RTSP lease expired, the retained application received a 503 resume with zero backend calls when inactive, then a 200 resume when active. Authenticated cancel returned 200. This wire test stopped at the RTSP URL and did not request video frames.
