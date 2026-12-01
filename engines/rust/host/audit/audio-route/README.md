# Windows audio output routing

The Host reads `audio_sink` and `virtual_sink` from the imported profile and uses the paired client’s `localAudioPlayMode` at launch. A resume to an idle application inherits its preference when the client omits the field and uses a new preference when the client supplies it. An additional viewer shares the active route. With host playback disabled, the preferred virtual adapter is Steam Streaming Speakers. An explicit virtual sink can be identified by endpoint ID, friendly name, device description or adapter name, in that order. When the virtual sink is missing the Host uses the configured physical sink or current Windows default. A missing explicitly requested physical sink ends audio for that session while video and input continue.

Configured virtual sink names accept Sunshine’s encoded form `virtual-(Stereo|Surround 5.1|Surround 7.1)<endpoint-id>`. Endpoint selection uses the case-sensitive ID suffix. Regular names use the existing field matching. RustAnything replayed 25 names against Sunshine’s pinned parser, including empty suffixes and case mismatches. Three Rust unit tests also cover parsing and endpoint selection. The negotiated stream channel count determines the Windows format candidates. In a paired stereo session using the encoded Steam endpoint ID, all three Windows audio roles selected that endpoint, both receiver test tones decoded in their intended channels, and disconnect restored the original roles and format.

For virtual output, Rust selects 48 kHz formats for 2, 6 or 8 channels at the current device’s valid bit depth. A session saves the output for the console, multimedia and communications roles and the prior virtual device format before modifying Windows. The per-user file lock protects the journal across Host profiles. Disconnect restores the session’s changes. The next Host startup can also recover after process termination. Roles that the user independently redirected are preserved.

## Differential replay

On Windows, build the oracle with the modified `.21-device-access` Sunshine sources. The fixture compiles the original `audio.cpp` sink selection and `platform/windows/audio.cpp` WAVEFORMATEXTENSIBLE constructors. The Rust driver compiles the same selection and format code used in the running Host. The 192 cases compare selected endpoint and the bytes of each proposed format in order, including an unsupported bit depth. Windows COM calls, endpoint enumeration and restoration are exercised separately on the machine.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

## Speaker and recovery checks

The paired Windows receiver used the SDL disk renderer to capture decoded 48 kHz float samples. In the remote-playback sessions all three Windows roles pointed to Steam Streaming Speakers while connected. In separate trials, host playback used the original speakers, a missing virtual sink fell back to the original speakers, and an explicitly selected sink took precedence for host playback. With an unavailable explicit physical sink, the desktop and F15 still worked and the receiver got no audio packets.

The player below writes one frequency at a time on its designated channel. The verifier checks marker order, duration and channel separation. During a real session, run the player with the negotiated virtual device active and pass the receiver’s raw float output to the verifier after disconnect. This fixture uses the NAudio assemblies installed with the Windows Host and Python with NumPy.

```powershell
python speaker_probe.py write speakers.wav --channels 8
./play-speakers.ps1 -File speakers.wav
python speaker_probe.py verify rx.raw --channels 8
```

The Windows receiver decoded all six 5.1 markers and all eight 7.1 markers in the intended positions. For 7.1 the Host process was deliberately terminated while the virtual output was selected. Starting the next Host recovered the three original roles and the exact saved format bytes. In a separate 5.1 session, a manual change to the communications output survived disconnect, and the other roles and virtual format returned to their original values. These checks used the virtual adapter. Physical surround speakers remain untested. The [installed service stop checks](../service-stop/README.md) verified restoration while the service remained stopped.

## Default output change during an active stream

When a managed virtual output loses a Windows render role, the audio worker records the latest external choices before reselecting the virtual output. A shared route lock serializes reselect operations across viewers. If the virtual endpoint is unavailable, WASAPI can follow an available default while the worker retries the managed route. A new Console endpoint also supplies the valid bit depth for the virtual format. The negotiated channel count stays the same, and each viewer reopens WASAPI when the format changes. A change limited to the Communications role keeps the current format.

RustAnything matched 39 recorded role outcomes, capture targets, and failures. The Rust cases also verified ordering of the temporary journal and role writes, preserving later external choices, suppressing duplicate writes, and retrying an endpoint that becomes available during cooldown. The replay models Windows API results.

A second RustAnything replay matched 105 original format outcomes, including the final format bytes and the order of attempted formats. It covered 16, 24 and 32 valid bits, an unsupported bit depth, unreadable format properties and driver rejection of the preferred candidate. The Rust recovery checks also verified interrupted format writes, with either the previous managed format or the proposed format on disk. If the driver substitutes a different format or changes it while returning an error, Rust records the actual format for recovery and reports the selection failure.

Real paired Windows streams covered automatic and explicit virtual endpoint selection. In both cases, after changing the Console and Communications roles, the Host reacquired the Steam virtual endpoint and the existing receiver decoded new left and right markers. Two concurrent viewers received the same post-change markers after a single reselect. A host-playback session followed the original default, an alternate output and the restored default, decoding three ordered tones in the same session. Finally, terminating the isolated Rust Host left its latest choices in the actual recovery file. Restarting it restored those choices and the prior virtual format, then cleared the recovery file. Each trial returned Windows audio to its test baseline.

In the live format trials, a Console change moved the Steam endpoint from 24 to 16 valid bits. A Communications-only change kept 16 bits. Two concurrent viewers reopened WASAPI after one format change, decoded new stereo markers and rendered at 60 fps with both RTSP sessions intact. In a separate session the actual format readback was 24 → 16 → 24 → 16. After forced termination and restart the isolated Host restored the latest Windows role choices and the exact original virtual format. The 32-bit path and driver errors were exercised with modeled endpoints.

## Restoring an endpoint that returns after disconnect

On final release the Rust Host tries to restore the owned route. A
failed attempt leaves its recovery record in place and starts up to
15 delayed attempts two seconds apart. Each attempt takes the endpoint
lock again and stops if its journal generation has been replaced. The
last attempt leaves the journal available for the existing startup
recovery path if the device is still absent.

RustAnything replayed the pinned Sunshine availability behavior against
the Rust retry loop at 46 boundaries. Seven additional cases covered
journal replacement, unrelated role and format changes, linked Windows
roles, and preservation after retry exhaustion. The comparisons used
simulated endpoints. Physical disconnect and endpoint return remain
an end-to-end check.

## Restart with a disconnected output

On startup the long-lived Host retries an unfinished session route every two
seconds, for up to 30 seconds. The recovery record identifies the output that
the Host selected and the previous output for each Windows role. Older records
receive a generation under the route lock before the retry is scheduled. A
one-shot service cleanup helper still returns its synchronous result.

An unavailable output for one role can no longer prevent restoration of the
other roles or the virtual endpoint format. If Windows changes a second role
as a side effect of a successful write, the Host records its observed before
and after values so a retry can undo that change. A later independent device
choice takes precedence. Starting without a recovery record leaves a user's
Steam default alone, including when a physical streaming sink is configured.

`verify_role_restore.py --source SUNSHINE_GIT --cxx G++.EXE --rustc RUSTC.EXE
--rust-anything RUST-ANYTHING.EXE --output SCRATCH` compared all 64 combinations
of successful, missing, invalid and failed role writes with the pinned
`audio_control_t::set_sink`. Rust tests separately exercised independent
outputs, linked role changes, a restart after partial restoration, and a
previous generation without an ID. These failure and recovery tests used
injected endpoints. A real multi-output unplug/replug is still pending.

An isolated Windows Sandbox Host then started twice with a dedicated legacy
record referring to a nonexistent endpoint. Windows returned
`0x80070490` and Console, Multimedia and Communications remained on their
original shared endpoint. The old retry left a replacement generation intact
for 4.403 seconds. In the second run, correcting the same generation's saved
endpoint to the real one let the running Host complete recovery autonomously
in 1.531 seconds. The fixture changed its private journal to exercise the retry.

The same Release binary subsequently streamed to the previous Sandbox Qt
pairing without a new PIN. The H.264 renderer reported 33.301 FPS. Of the
2,505,600 bytes of decoded float PCM, eight 100 ms windows per channel
matched the 419 Hz left marker and the 529 Hz right marker. Closing that
playback window removed it in 102 ms. The Host was idle at 333 ms and the
viewer exited at 462 ms. This timing starts when the test requests a window
close. It does not include the WPF control panel's final reconnect status.

The local Sandbox results are `audio-route-startup-recovery.json`,
`audio-route-known-client-53419.json` and the corresponding `.raw` PCM under
`work/windows-sandbox-qa/0.2.185.68/results` in the QA workspace. Both tests
used SHA-256 `B993039BFCB062D563C3CF01C9DB4378BA75C3640EE82B92AFA1C9AC824E786D`.

## Windows sink availability and audio control startup

Pinned Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` asks
`IMMDeviceEnumerator::EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)`.
Its preferred match is endpoint ID, then device friendly name, description,
and finally adapter friendly name. For automatic Steam selection it searches
only the adapter field. The native Host's `Devices::endpoints`, `matched` and
`Route::select` apply those rules to configured route names.

`verify_sink_availability.py` compiled the pinned `is_sink_available`,
`match_steam_speakers`, `match_all_fields` and `find_device_id` against a
fixture implementing the Windows collection and property reads. RustAnything
5.0.2 compared them with the production Rust matcher across all 16 active
subsets of four endpoints. Each case checked 12 queries and the Steam adapter
selection, including competing field priorities, duplicate friendly names, a
missing property, case mismatches and unknown or empty names. All 208 results
agreed. Rust explicitly rejects an empty selector so unreadable properties
represented as empty strings cannot count as an available device.

For display recovery, Sunshine keeps an audio context and polls for the saved
Host endpoint or its configured fallback. Rust takes the actual default ID
for each role, observes a role falling back when its device goes away, and
recovers only recorded changes. It now queries the changed role's saved ID
directly using `GetDevice` and `GetState`. An unrelated endpoint disappearing
during enumeration can no longer abort that observation. An inactive state or
`ERROR_NOT_FOUND` means unavailable. Failures such as access denied propagate
so a failed query cannot create a false disappearance record.

The three focused tests cover active, disabled, not-present and unplugged
states, missing devices, failed reads and independent user choices. All 17
audio route unit tests passed. A separate Windows Sandbox run read one real
active endpoint, checked its ID and returned properties, and confirmed that a
well-formed missing ID returned unavailable. A private recovery journal
waited for the missing device and retired stale work while preserving all
three actual Windows defaults. Windows returned `E_INVALIDARG` for a
malformed endpoint ID during fixture development. The final guest test passed
in 0.11 s. The workspace receipt is
`work/windows-sandbox-qa/0.2.185.68/results/readonly-audio-endpoint-recovery.log`.

Sunshine's audio-control constructor creates the policy object and enumerator
up front. Rust creates the enumerator for discovery and creates the policy
object when a selection or recovery requires writes. An unmodified default
capture can therefore proceed without opening the policy writer. The Host
uses DXGI in capture discovery and initializes the COM apartment for the
audio worker or recovery operation. Its startup recovery requires an owned
journal. The successful paired Windows route and restart receipts above cover
the normal COM paths. Injection of both constructor failures and independent
physical HDMI hotplug remain open.

To replay the field selection, run
`python verify_sink_availability.py --source SUNSHINE_GIT --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH`.

## Optional Steam Streaming Speakers installation

On x64, the audio route reads Sunshine's `install_steam_audio_drivers`
setting. Its default is enabled. When there is no active Steam adapter, the
Host looks in Windows' Common Program Files (x86) known folder under
`Steam/drivers/Windows10/x64`. It checks both the INF and SYS as members of
the local CAT using Windows' driver-signature policy, checks the signed INF
for Valve's Media-class speaker hardware ID, and holds the three files open
against modification during validation and installation. It resolves
`DiInstallDriverW` from System32 and passes flags zero. A missing or
untrusted package leaves the current capture route available.
[Windows catalog verification](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/ns-wintrust-wintrust_catalog_info)
[DiInstallDriverW](https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-diinstalldriverw)

A private route journal records the three original roles before invoking
Windows. Following a successful install the Host allows five seconds for
PnP and render-role changes. If a newly introduced Steam adapter becomes
a default, the existing independent-role recovery restores that role. A
role with no original endpoint has no target to restore. A separate user
selection is preserved. A restart reads the same journal. For a remote
session that hides the Steam render endpoint, the Host checks the real
present PnP instance, its bound OEM INF and the corresponding driver-store
catalog. If this matches the vendor catalog it skips the install and wait.

Windows Sandbox received only the user's existing vendor INF, SYS and CAT.
Independent Windows SDK `signtool verify /kp /c` checks passed for both
catalog members. The Host's native verifier accepted the genuine package and
separately rejected an altered INF, SYS and CAT. The normal route also stayed
usable when the SYS under the vendor path failed verification.

| Production route acquisition | Measured elapsed ms | Windows result |
| --- | ---: | --- |
| Package absent | 0 | No package or device created |
| Configuration disabled | 0 | Vendor files present, driver store unchanged |
| Altered SYS | 32 | Windows trust rejection; driver store unchanged |
| Genuine local package | 5,296 | `oem0.inf` installed, present root speaker device bound, no reboot requested |
| Next process, same bound package | 145 | Same OEM INF and catalog, installation skipped |

All five acquisitions returned with the three actual default roles intact and
without a pending journal. The test removed its new OEM package and PnP
instance; the initial and final inventories were empty. The guest's audio
redirection exposed no *active Core Audio Steam output* even after Windows
registered the present root device. Audio on the newly installed endpoint
and a real installer-induced role change remain unverified. A separate Rust
test covers interruption, the delayed adapter, an external role choice and a
role previously without a default. Eighteen audio route tests passed. The
192-case route/format and 64-case role-write RustAnything replays also passed.

`steam-speaker-sandbox.json` contains the bound service, package, hashes and
per-case receipts. The two guest acceptance scripts expect their matching
Host test executable named `audio-tests.exe` next to them in the mapped
`C:/PiuLinkQA/Input/steam-speaker-proof` folder. Put the three local vendor
files in its `valve-package` subdirectory. Run `Test-Readonly.ps1`, then
`Test-Lifecycle.ps1` as the interactive Sandbox administrator. The lifecycle
fixture checks the initial inventory before copying files and only removes the
package created by its own run. The repository contains the scripts and
receipts. The driver files are supplied by the user's installed Steam client.
