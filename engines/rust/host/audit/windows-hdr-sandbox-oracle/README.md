# Windows Sandbox HDR setter comparison

The C++ fixture extracts the original `is_W11_24H2_OrAbove`, `WinApiLayer::getHdrState` and `WinApiLayer::setHdrState` definitions from `src/windows/win_api_layer.cpp` at PiuLink Sunshine's libdisplaydevice pin `fe7e6a81f65deae91594702e1a185f47229745b9`. It records the raw Win32 results with compile-time wrappers and uses the original `SDC_VALIDATE | SDC_USE_DATABASE_CURRENT` settings-entry check. The executable embeds Windows 10/11 compatibility so `VerifyVersionInfoA` can select the dedicated HDR path on 24H2 and later.

## Observed on December 1, 2026

The Windows Sandbox guest started in SDR on `\\.\DISPLAY1`. The pinned C++ path selected dedicated HDR and produced these results on active target 256. Both validation checks returned success.

| Stage | Result |
| --- | --- |
| Initial type 15 query | SDR |
| Enable via type 16 setter | Returned Win32 31 (`ERROR_GEN_FAILURE`) |
| Fresh same-target type 15 query | HDR |
| Disable via type 16 setter | Returned Win32 0 |
| Fresh same-target type 15 query | SDR |

The [recorded trace](sandbox-trace.jsonl) includes source and target IDs, adapter LUID, and successful monitor-interface-path correlation before readbacks. The fixture exited 5 because the enable setter reported failure, even though the subsequent SDR → HDR → SDR states were observed. Its final `ObservedHDRAndRestoredSDR` event requires both setter success and observed HDR/SDR. The final `KnownSameTargetSDR` event independently confirms cleanup.

The candidate Rust worker had returned the same Win32 code from its dedicated setter. That return code alone cannot establish whether the requested state applied. Use a fresh same-target state check and retain recovery ownership when identity or state is uncertain.

## Reproduce in Windows Sandbox

Copy the fixture sources to a scratch directory and build with x64 MSVC and Windows SDK 10.0.26100. Pass the path to a checkout whose Git object database contains the pinned libdisplaydevice revision.

```powershell
& .\Build-HdrSetterOracle.ps1 -LibDisplayDevice 'C:\src\libdisplaydevice'
```

The build creates `sandbox-hdr-oracle-input\hdr-oracle` beside the fixture directory. Stage the `hdr-oracle` folder beneath the guest's `C:\PiuLinkQA\Input` mapping. Both the script and executable require the guest identity and exact mapped paths. The guest requires an existing writable `C:\PiuLinkQA\Results` mapping.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\PiuLinkQA\Input\hdr-oracle\Test-GuestPinnedHdrSetter.ps1
```

The script defaults to the guest's primary GDI source and accepts an explicit `-Source`. Run in an idle guest. The fixture requires a uniquely mapped, stable SDR target. It re-verifies the same source, target and monitor interface before restoring, including after a failed enable call.

The guest writes `hdr-sunshine-oracle.jsonl` and `hdr-sunshine-oracle-status.json` in its results mapping. Exit 0 indicates a successful enable call followed by observed HDR and restoration to SDR. Exit 2 indicates guard rejection, exit 3 a failed validation gate, and exit 4 no stable SDR baseline. Exit 5 indicates an enable or HDR verification failure with the target confirmed back in SDR. Exit 6 indicates unresolved restoration.
