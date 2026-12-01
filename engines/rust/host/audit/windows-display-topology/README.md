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

This is the calculation used by the differential fixture. Runtime integration
still needs CCD path validation and application, primary selection, a crash-safe
restoration record, and audio migration when a display disappears. The existing
Rust Host changes resolution, refresh rate and HDR on an active route. A protected
PiuLink display request can also enter through the existing Windows Host display
service.

Run on Windows with MSVC, the Windows SDK, Python, MSVC-target Rust and RustAnything
5.0.2. The output directory receives the C++ recording and `replay.json`.

~~~powershell
python verify.py --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
~~~
