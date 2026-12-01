# Windows application shutdown

The reference compiles the pinned Sunshine `14ffa6f` implementation of
`terminate_process_group`, the Windows job queries and the window callback.
It creates a real Boost.Process child and job. The Rust driver starts the
same fixture through the production `app_process::Process` and calls
`close`, the operation that runs before the application's undo commands.

In Windows Sandbox, RustAnything matched all six scenarios. A marker records
delivery of WM_CLOSE; a second marker records the application's voluntary exit.
The reference also waits on a handle to confirm termination. The Rust driver
checks the process handle and job accounting as soon as `close` returns.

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
