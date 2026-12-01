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
the additional devices that share its resulting group, and every topology group
in order. With an explicit inactive target, the verify calculation preserves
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
primary switches, activating inactive devices, exclusive topology application,
and display-related audio migration remain open.

Run on Windows with MSVC, the Windows SDK, Python, MSVC-target Rust and RustAnything
5.0.2. The output directory receives the C++ recording and `replay.json`.

~~~powershell
python verify.py --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
~~~
