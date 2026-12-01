# Windows application start, resume and shutdown

RustAnything records the running-state branches from the modified Sunshine `proc_t::running()` and replays them against the Rust function used by the Host. All 96 running-state combinations passed. Inputs include a running process group, root process exit code, wait-all, auto-detach and observations at 4,999 and 5,000 ms. The clock and OS observations are controlled inputs.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --check-lifecycle --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

The second test uses the Windows executable, a temporary private profile, a paired TLS client and real child processes. A second preparation command exits with code 7. Only the first step is undone. After correcting the configuration, launch succeeds, a lost RTSP connection leaves the application running and resume reuses the process. Cancel stops the process tree and runs the configured undo commands in reverse order. The fixture checks working directory, redirected output and session environment.

The paired Windows desktop receiver was also interrupted during playback and relaunched. The same application PID and fresh desktop transitions were observed on the second connection. The local management close then returned the Host to idle.

Lifecycle checks also run global preparation before per-app preparation, fail at both levels, opt an app out of global preparation, and cancel a commandless desktop with global steps. Undo runs in reverse order, including global steps. Changes to sunshine.conf take effect on engine restart.

System-account elevation, UWP activation, a real Steam session and browser CSRF-token compatibility still need separate coverage.

## Display restoration after the last application exits

The PiuLink Windows reference built from Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` compiles with `SUNSHINE_TRAY=0`. In `src/process.cpp`, `proc_t::execute` copies the selected app and ID. `terminate` finishes the process cleanup and undo commands, then calls `display_device::revert_configuration()` when the saved name is nonempty and the previous ID is positive. It clears the ID after this check. Editing or deleting the catalog entry during playback preserves the launched copy. A second termination therefore schedules no additional restore. The last viewer disconnect also checks the running app and the revert-on-disconnect option in `src/stream.cpp`. The explicit cancel handler in `src/nvhttp.cpp` independently requests restoration.

The Rust launch path captures the name predicate with the application session. Success and failed startup share a single completion callback after cleanup. The display coordinator reschedules an existing restore from app completion and discards an outstanding apply only if that exact session owns it. Reusing an ID or a title for a new session cannot redirect the old callback. With an empty title, the owned display still has a recovery path when the last viewer has disconnected and the app later exits. In the pinned source that particular sequence can leave the changed display in place until another operation requests recovery.

The RustAnything replay adds 40 application-exit cases, for 136 total. It compiles the pinned selection, name getter and termination guard, edits the source entry, then terminates twice. It compares the number of display requests at each termination against the production Rust predicate, including empty and whitespace-only names and signed ID boundaries.

A paired Windows Qt client in Windows Sandbox requested HEVC HDR in a visible SDL window, received the first video packet and closed normally with the application still running. After 1.8 s the fixture signaled the child to exit on its own. The Host reported idle in all three trials. Windows' HDR-enabled bit on the same output changed from off to on during streaming and back to off after app exit. The virtual target reported SDR at 8 bpc throughout, and DXGI could not match that output. These trials measure restoration of the Windows setting. The Host cleared its recovery journal before fixture cleanup. With a configured 3,500 ms delay, the previous build restored 1,979 ms after the exit signal because its disconnect timer was still running. The fixed build measured 3,699 ms for the named app. The empty-title app with revert-on-disconnect disabled measured 3,676 ms. These times include the child's exit, the display change and the polling interval. The Windows display and timing readbacks are summarized in [windows-display-exit.json](windows-display-exit.json).
