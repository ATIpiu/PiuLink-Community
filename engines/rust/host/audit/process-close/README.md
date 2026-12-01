# Windows application shutdown

The reference compiles the pinned Sunshine `14ffa6f` implementation of
`terminate_process_group`, the Windows job queries and the window callback.
It creates a real Boost.Process child and job. The Rust driver starts the
same fixture through the production `app_process::Process` and calls
`close`, the operation that runs before the application's undo commands.

The fixture records delivery of WM_CLOSE and writes a second marker after
its message loop exits. A cooperative filtered loop wakes via WM_APP, the
message it normally dispatches. Both drivers additionally check the kernel's
process exit code to distinguish voluntary exit from forced termination.
The reference waits on a handle to confirm termination. The Rust driver checks
the process handle and job accounting as soon as `close` returns.

| Application | Grace period | Close received | Voluntary exit | Termination confirmed |
| --- | ---: | --- | --- | --- |
| Window with an ordinary message loop | 1 s | yes | yes | yes |
| Window filtering for WM_APP | 1 s | yes | yes | yes |
| Window ignoring WM_CLOSE | 1 s | yes | no | yes |
| Ordinary window with immediate termination | 0 s | no | no | yes |
| Application without a window | 1 s | no | no | yes |
| Parent waiting on a child with a filtered window | 1 s | yes | yes | yes |

The pre-fix driver compiled from `777729e` posted WM_CLOSE. In the filtered
window test the application never observed it and the timeout expired. On the
recorded failing run, the process handle was still unsignaled when the close
routine returned. The fix uses Sunshine's asynchronous cross-thread
`SendNotifyMessageW` and waits for the main process handle within the existing
five-second cleanup budget. The Rust callback checks current job membership
for each window. The original uses a snapshot of member PIDs. Access-denied
process handles and failures to query a job are outside these six cases.

Build with `python prepare.py --sunshine SUNSHINE_REPO --cxx G++.EXE --cargo CARGO.EXE --out BUILD`.
Place `rust-anything.exe` (5.0.2) beside the three output executables and
`inputs.jsonl`. In an isolated Windows desktop, run
`replay.ps1 -Binaries BUILD -Output EMPTY_TEST_DIRECTORY`. Local guest
receipts are `process-close-regression.json` and `process-close-replay.json`
under `work/windows-sandbox-qa/0.2.185.68/results`.

## Cancel during a paired desktop stream

One ordinary paired Qt client streamed the same desktop application twice in
Windows Sandbox. Both runs presented two distinct desktop colors (256 and
305 matching receiver samples). The application used a filtered message
loop and a configured two-second grace period. Each measurement starts
when the fixture sent the real client-certificate-authenticated `/cancel`.

| First observation after sending cancel | Installed .78 worker | Worker from `b2a5e01` |
| --- | ---: | ---: |
| Application exited | 2023 ms, code 1 | 37 ms, code 0 |
| Successful cancel response | 2039 ms | 85 ms |
| Authenticated Host idle | 2039 ms | 100 ms |
| Qt window gone | 84 ms | 100 ms |
| Qt process exited | 282 ms | 286 ms |

The fixed worker delivered WM_CLOSE and the application wrote its marker
after leaving the message loop. The .78 application wrote neither marker.
A preliminary fixture wrote its second marker inside the window procedure,
before the loop ended. Both applications ultimately exited with code 1
in those preliminary trials. The corrected six-case RustAnything replay
and the table above check actual exit codes. A legacy boolean in the live
harness expects the old marker text; the separate marker readback checks
the two real files and their matching executable hashes.

Each version was measured once, with a 10 ms observation interval.
The candidate kept the .78 installation in place and ran in a separate
profile. The local receipts are `filtered-cooperative-{old,fixed}-53419.json`,
`filtered-cooperative-{old,fixed}-cancel.json` and
`filtered-cooperative-markers.json` in the same results directory.
