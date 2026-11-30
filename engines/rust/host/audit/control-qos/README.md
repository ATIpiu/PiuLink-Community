# Windows ENet control-channel priority

The Windows Rust Host requests a qWAVE Control flow when ENet sends its first verification reply to the session peer. If three transmitted verification replies receive no acknowledgement, the fourth and subsequent sends use ordinary UDP. The transport counts full datagram sends so a local would-block result by itself does not count towards the threshold. It uses the existing session IP and ENet connection-data checks. The flow is dropped on session exit or if a different endpoint completes authorization.

From an x64 MSVC developer prompt, run against the ENet submodule checked out by Sunshine's pinned Moonlight common-C source:

```powershell
python verify.py --enet PINNED_ENET --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything recorded the original ENet `protocol.c` retry condition at `c7353c059373f8d3fc83d451f8f1a477be3dc94e`. All 161 retry and acknowledgement traces matched the production Rust decision. The fixture provides the original branch with a modeled loss counter. A separate Windows UDP test drives two actual ENet hosts and discards the first three verification replies. It observes the Host enter the untagged state, then confirms that the authenticated connection data and a reliable message arrive. The Host crate passed 45 tests with 10 hardware or integration tests excluded from the default run.

The original paired Windows receiver connected three times to the isolated candidate. Windows declined qWAVE on loopback with error 1168. The receiver displayed HEVC video after 1.897, 1.846 and 1.874 seconds from process startup and sustained 60.0–60.2 rendered FPS. Each trial verified two more source shades and a return to idle. This covers the real paired path when qWAVE is declined. An end-to-end WAN trial with a route that filters DSCP tags remains open.

Three further sessions bound the candidate explicitly to IPv6 loopback. The same Windows pairing rendered first frames in 1.889, 1.778 and 2.001 seconds and sustained 60.1–60.7 FPS. These trials use an explicit native IPv6 listener on a development port.
