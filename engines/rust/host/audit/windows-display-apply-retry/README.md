# Windows display preparation retry

## Pinned behavior

This comparison uses Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` and its libdisplaydevice pin `fe7e6a81f65deae91594702e1a185f47229745b9`.

| Path in pinned source | Behavior |
| --- | --- |
| Sunshine `src/display_device.cpp:32,776–791` | One immediate apply. Only `ApplyResult::ApiTemporarilyUnavailable` requests another attempt, with a 5,000 ms delay. Success and every other result stop the slot. |
| libdisplaydevice `src/common/include/display_device/retry_scheduler.h:126–180,219–259,296–304,372–392` | The default `Immediate` callback executes on the scheduling caller under the scheduler mutex. One background slot retries after completion plus the interval. The last duration repeats without a count limit. A replacement installs its own deadline or clears the previous slot if its immediate callback stops. The worker and caller serialize on the same mutex. Exceptions stop the slot in either context. |
| libdisplaydevice `src/windows/settings_manager_apply.cpp:26–45` and `src/windows/win_display_device_general.cpp:20–28` | On entry, `isApiAccessAvailable` validates Windows' database with `SetDisplayConfig(0, nullptr, 0, nullptr, SDC_VALIDATE \| SDC_USE_DATABASE_CURRENT)`. Any nonzero result returns the temporary status before topology or settings writes. Later preparation errors are terminal to this scheduler. |
| Sunshine `src/display_device.cpp:645–660,793–795` and `src/stream.cpp:1941–1954` | On the last viewer's disconnect, the revert replaces pending apply if the revert-on-disconnect flag is set or no launched app remains. A configured positive revert delay schedules the revert without an immediate attempt. With a retained app and reversion disabled, the previous apply stays scheduled. |
| Sunshine `src/nvhttp.cpp:831–840,871–890,973–995,1039–1047` | First launch/resume schedules apply before probing encoders. After a temporary result, launch can proceed while the retry slot is armed. Failed first launch and authenticated cancellation schedule revert through their existing paths. |

The HDR setter observation in [the Sandbox setter comparison](../windows-hdr-sandbox-oracle/README.md) occurs later in the transaction. Its `DisplayConfigSetDeviceInfo` call returned Win32 31 with same-target HDR readback. Apply retry uses the entry validator's result. The setter's readback and journal recovery rules still apply after any write.

## Evidence

`verify.py` builds the original apply/revert callback definitions and original result enums extracted from Git objects. It compiles the pinned scheduler header, stop token implementation and logging sources directly. A fake settings manager injects the apply/revert outcomes. The C++ process checks the first invocation's thread, measures actual wall-clock gaps, and queries the slot under its mutex after each scenario. The Rust candidate models a monotonic deadline, owner generation and display binding. RustAnything aligns callback order and terminal slot state.

- **17 of 17 RustAnything replays passed.** These cover immediate success, each terminal outcome, transient recovery, exceptions, reversion on disconnect, configured delayed reversion, request replacement and shutdown. An additional viewer sharing the same desktop generation leaves its retry intact before capture binds.
- **Two policy differences were checked separately.** The pinned pending apply fires after the last viewer leaves when a launched app is retained and reversion is disabled. It also remains eligible after capture binds. The proposed Rust policy cancels pending apply in both cases. Existing restoration for an already-applied lease can still follow the retained-app policy.
- **Two Rust tests passed.** The candidate rejects early and stale-generation timer wakes and rejects a queued wake after capture binding. The replacement case delivers the obsolete timer while the newer generation is waiting.
- The original callback intervals for repeated temporary failures were **5,011 ms** and **5,003 ms** in the first run. The replacement received a new **5,011 ms** wait relative to its own callback. A **400 ms** configured revert delay produced a **404 ms** wait after disconnect.

The verifier writes `summary.json`, `replay.json` and replay inputs into its scratch directory. The fake manager provides terminal/time/ordering evidence. Recovering actual CCD access, reopening a capture device after a display change, and races in the shipping session worker still require integration validation.

## Smallest safe integration

Put the typed pre-mutation access result and pending apply deadline at the entrance to `DisplayModes::begin`, where the current code coordinates mode/HDR application and pending restoration. Reuse its condition-variable worker and existing five-second interval. An outstanding restore takes priority. After recovery checks, probe access before taking the native apply path. Keep errors after a journaled write on the existing compensation and recovery path.

Give the pending request the shared desktop generation and its own weak liveness marker. Schedule only the first eligible native desktop request. The last viewer, a replacement, a protected display preparation, capture binding or shutdown can invalidate the generation. Give a replacement its own immediate attempt and deadline. Keep the apply-begin, invalidation and binding decisions under one serialization boundary. A worker that wins this boundary before cancellation can complete its in-flight transaction through normal journal ownership. A worker that loses it performs no write. Use the same lease token to hold any successful late changes through normal restore and bounded shutdown. Five-second waits stay off the HTTP request thread and outside the session registry mutex.

The existing order in `src/session.rs:472–497` prepares the display and immediately selects an encoder. RTSP advertises that selection and negotiates media later, then `src/media.rs:1267–1278` starts capture. `first_frame_sent` is already too late to serve as the guard. For topology-changing retries the binding cutoff must be before the encoder/topology/route decision unless production is extended to refresh or rebind those choices before advertising them. For an HDR-only retry, a later pre-capture cutoff requires verification that the active route, negotiated format and encoder stay valid. Without that extension, retaining the cutoff means typical fast starts can leave the first five-second retry ineligible. A parity implementation that also applies changes during a live stream requires coordinated capture restart and shared-viewer handling.

## Windows Host integration

`DisplayModes::begin` now schedules the five-second retry when the pre-mutation Windows display database validation fails. Journal failures and later Windows write errors take the existing recovery path. The restore worker gives pending restoration priority and owns the timed callback. The retry belongs to the shared desktop lease and can proceed while any viewer remains active. A dropped or replaced lease cannot apply its retired request or cancel the replacement.

Codec probing uses synthetic encoder input. The current native leases can adjust resolution and refresh on an active route or switch the HDR setting while preserving display topology. RTSP PLAY links the pending request to the shared capture. The worker and capture coordinate through the capture generation. When the settings change, media stops sending old frames and resumes from a keyframe from the rebuilt capture using the negotiated encoder settings. Other topology paths still need independent validation.

The Sandbox test build injects a single preflight failure, after which application uses the Windows SDK. The paired Windows client rendered before and after an actual live retry in one RTSP session. An early-cancel trial stayed in SDR with no late apply, and a production build without the fixture passed ordinary paired launch and close. Two separately paired receivers also resumed rendering after the same live display retry. Closing one left the other active, including when the initiating client exited ahead of the timer. The last receiver restored the desktop. A separate pixel test sampled the old and new desktop marker colors in the same rendered Qt window. The desktop HDR user setting changed while the Sandbox active output remained 8-bit SDR. [Run evidence](../functional-acceptance.md#串流中的显示配置重试)

## Reproduce offline

Run on Windows with x64 MSVC, Windows SDK 10.0.26100, Python, MSVC-target Rust and RustAnything 5.0.2. Pass local repos containing the pins and a scratch folder outside the feature checkout.

```powershell
python verify.py --sunshine $sunshine --libdisplaydevice $libdisplaydevice --rustc $rustc --rust-anything $rustAnything --output $scratch
```

Use `--msvc`, `--windows-sdk` or `--sdk-version` for a different toolchain location. The C++ reference uses the original wait intervals. Allow about a minute for extraction, builds, measurements and double recording. No guest, physical display or installed streaming process is involved.
