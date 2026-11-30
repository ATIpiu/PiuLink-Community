# Windows ENet control-channel priority

The Windows Rust Host requests a qWAVE Control flow when ENet sends its
first verification reply to a peer at an authorized session address.
Each remote UDP endpoint owns its retry count and flow. If three
transmitted verification replies receive no acknowledgement, the fourth
and subsequent sends to that endpoint use ordinary UDP. A local
would-block result leaves the count unchanged. Rejecting or disconnecting
one peer releases its flow.

From an x64 MSVC developer prompt, run against the ENet submodule checked out by Sunshine's pinned Moonlight common-C source:

```powershell
python verify.py --enet PINNED_ENET --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything recorded the original ENet `protocol.c` retry condition at `c7353c059373f8d3fc83d451f8f1a477be3dc94e`. All 161 retry and acknowledgement traces matched the production Rust decision. The fixture provides the original branch with a modeled loss counter. A separate Windows UDP test drives two actual ENet hosts and discards the first three verification replies. It observes the Host enter the untagged state, then confirms that the authenticated connection data and a reliable message arrive. The Host crate passed 45 tests with 10 hardware or integration tests excluded from the default run.

The original paired Windows receiver connected three times to the isolated candidate. Windows declined qWAVE on loopback with error 1168. The receiver displayed HEVC video after 1.897, 1.846 and 1.874 seconds from process startup and sustained 60.0–60.2 rendered FPS. Each trial verified two more source shades and a return to idle. This covers the real paired path when qWAVE is declined. An end-to-end WAN trial with a route that filters DSCP tags remains open.

Three further sessions bound the candidate explicitly to IPv6 loopback. The same Windows pairing rendered first frames in 1.889, 1.778 and 2.001 seconds and sustained 60.1–60.7 FPS. These trials use an explicit native IPv6 listener on a development port.

## Shared ENet listener

RTSP reserves connect data on the shared listener and permits its use at
PLAY. The listener matches the connect data and authenticated address,
then routes received control records by ENet peer ID. Each media session
still owns its own key, incoming replay state, outgoing sequence, and
input handling. Reliable records queue on their assigned peer. HDR and
shutdown retain their synchronous flush calls. The listener closes once
the last session releases it.

RustAnything matched 36 modern connect-data and existing-peer cases
against the extracted original selection function. Windows IPv4 and IPv6
tests opened two real ENet connections on one server port and two distinct
client ports. Wrong tokens, mismatched addresses, and connections before
PLAY were rejected. Valid records opened only with the expected keys.
One client disconnected while the other continued to receive encrypted
control records. The verification-loss test dropped three replies for
one peer and kept the other peer's confirmed handshake state.

The original paired Windows .50 receiver completed two Release Host
streams at 60.9 FPS with both stereo markers. It received the configured
bitrate acknowledgement in each. Pending negotiation, active playback
shutdown and application undo also passed. This covers shared control
transport. Full simultaneous playback and the original legacy IP-only
control handshake remain open.
