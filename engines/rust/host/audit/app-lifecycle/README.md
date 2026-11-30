# Windows application start, resume and shutdown

RustAnything records the running-state branches from the modified Sunshine `proc_t::running()` and replays them against the Rust function used by the Host. All 96 combinations passed. Inputs include a running process group, root process exit code, wait-all, auto-detach and observations at 4,999 and 5,000 ms. The clock and OS observations are controlled inputs.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --check-lifecycle --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

The second test uses the Windows executable, a temporary private profile, a paired TLS client and real child processes. A second preparation command exits with code 7. Only the first step is undone. After correcting the configuration, launch succeeds, a lost RTSP connection leaves the application running and resume reuses the process. Cancel stops the process tree and runs the configured undo commands in reverse order. The fixture checks working directory, redirected output and session environment.

The paired Windows desktop receiver was also interrupted during playback and relaunched. The same application PID and fresh desktop transitions were observed on the second connection. The local management close then returned the Host to idle.

Lifecycle checks also run global preparation before per-app preparation, fail at both levels, opt an app out of global preparation, and cancel a commandless desktop with global steps. Undo runs in reverse order, including global steps. Changes to sunshine.conf take effect on engine restart.

System-account elevation, UWP activation, a real Steam session and browser CSRF-token compatibility still need separate coverage.
