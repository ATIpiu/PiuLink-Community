# Windows service stop during a stream

The Windows service signals a per-worker event on service stop or a change of console session. Only LocalSystem can signal this event. The worker stops admitting launches, asks the active media and application workers to shut down and waits for their cleanup. This includes restoring the audio output, releasing inputs, and running the configured application undo commands. The supervisor allows 20 seconds for the worker to exit, then reaps its Windows job. On an unsuccessful exit it runs a bounded audio recovery helper under the original interactive user’s token before reporting that the service has stopped. The helper respects ownership of a live audio route and exits without opening a network listener.

## Original Windows behavior

`verify.py` extracts the stop branch from the pinned Sunshine `tools/sunshinesvc.cpp` and the graceful-exit decision and deadline from the Rust service. The seven RustAnything cases compare signaling, the timeout passed to the wait, and the fallback decision for signal failure, an immediate exit, a short drain, both sides of the deadline, the deadline itself and a failed wait. These fixtures simulate the OS wait. The installed trials below measured wall time with the actual Windows Service Control Manager.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

## Installed acceptance

All stop trials began with the original paired M367FC displaying the Windows desktop over LAN. An independent observer checked the service state, worker count, audio role IDs, virtual device format bytes and recovery journal before asking SCM to start the service again. Elapsed times include the local SCM command and waiting for the stopped state.

| Installed Windows suite | Workload | Observed while SCM reported Stopped |
| --- | --- | --- |
| 0.2.185.19 | Desktop and stereo loopback | Worker count zero after 0.688 s. Default roles still pointed at the Steam virtual device and the journal remained. Restart recovered the previous roles. |
| 0.2.185.20 | Same desktop and pairing | Worker count zero after 0.609 s. All roles restored and journal cleared. |
| 0.2.185.20 | Application with a short undo command | Stopped after 0.641 s. The undo command completed. The tablet’s stereo session had replaced a saved 7.1 virtual device format, which was restored byte-for-byte along with the roles. |
| 0.2.185.20 | Application with a 45-second undo command | Stopped after 20.672 s. The undo command started and was still waiting when the supervisor ended the job. Its process and the test application were both gone, the 7.1 format and all roles were restored, and the journal was clear. |

The temporary application catalog and the baseline stereo format were restored after the tests. An additional test used the installed Windows receiver with its original pairing on an isolated loopback port. During a live 7.1 stream the recovery helper refused to take the active route. After the test worker was killed, the same helper restored the original roles and device format without starting a new listener. All eight channel markers arrived in the recorded receiver PCM. A separate Windows-client attempt through the installed Host’s normal device-access workflow reached the one-time owner approval prompt and timed out without approval. The tablet trials exercised the installed service directly. After restarting that service, two further connections from the original tablet card rendered the desktop in 1.072 s and 1.070 s and both disconnected to zero streams and zero running applications.

A service stop/start was measured here. A Windows shutdown, restart of the entire computer, and a switch between two signed-in console users require separate acceptance.

## RTSP stop and pending negotiation

Host shutdown closes the base RTSP listener, signals any active media and
application workers, and waits for both before retiring their state. The
negotiation worker checks the stop signal between socket waits and closes a
partial request without a protocol rejection when shutdown is in progress.
Header and payload still share one overall read deadline. The worker
releases its listener copy before starting media playback.

RustAnything matched eight state fixtures extracted from the pinned
`stop` and `clear(true)` methods, including repeated stop. Real TCP tests
verified closure with both a partial header and a partial payload, and
acceptance of a valid record split across cancellation checks.

An isolated Windows Release Host accepted a launch from the original paired
Windows identity, then closed a stalled negotiation and its listener after
an authenticated restart request. Two further launches with the same
pairing played HEVC at over 60 FPS. Stopping each Host while it was playing
restored the original audio roles and virtual device format. The trial
with a configured application also finished its undo command before the
worker exited. The three process exits took 1.061, 1.559 and 1.117 seconds
from their respective authenticated requests. These trials exercised the
Host shutdown path on loopback. The installed SCM trials above cover
service-supervisor behavior.
