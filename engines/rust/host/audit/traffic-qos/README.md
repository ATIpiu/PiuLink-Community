# Windows media UDP QoS

The Rust Host applies the client's ANNOUNCE QoS fields to the media sockets after validating the peer's ping. Nonzero video requests use qWAVE AudioVideo and nonzero audio requests use Voice. The flows are non-adaptive. The Host continues ordinary UDP delivery if the library or registration is unavailable. Stream cleanup removes each flow while its socket is still open and closes its qWAVE handle. The normal loader only searches the Windows system directory. [Windows qWAVE flow registration](https://learn.microsoft.com/en-us/windows/win32/api/qos2/nf-qos2-qosaddsockettoflow)

From an x64 MSVC developer prompt:

```powershell
python verify.py --source PATCHED_SUNSHINE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything compares the original `enable_socket_qos`, address conversions and flow destructor with the production Rust implementation. A fixture DLL records the destination, scope ID, port, traffic class, flags, flow ID and operation order. All 42 traces match, including 12 cases on Windows IPv6 sockets with an IPv4-mapped destination. The mapped cases exercise QoS disabled, enabled, handle creation rejected, registration rejected, removal rejected and a rejected mapped connect on an IPv6-only socket. The fixture checks whether qWAVE used the socket's connected peer or an explicit destination. A separate check confirms handle closure for each flow attempt that opened a handle, including a failed registration or removal.

On a dual-mode Winsock socket, the Rust Host temporarily connects to an IPv4-mapped peer so that qWAVE can register the default peer without the unsupported mixed-family destination parameter. It restores the unconnected socket before returning from either registration outcome. An already-connected socket retains its peer. [Windows qWAVE flow registration](https://learn.microsoft.com/en-us/windows/win32/api/qos2/nf-qos2-qosaddsockettoflow) · [Winsock UDP connect and disconnect](https://learn.microsoft.com/en-us/windows/win32/api/winsock2/nf-winsock2-connect)

## Windows and LAN validation

- The production Rust candidate and the original Windows pairing ran three 720p60 HEVC desktop sessions on an isolated loopback port. Windows qWAVE rejected every video and audio request for this route with error 1168. The verified visible first frames appeared 1.855, 1.812 and 1.808 seconds after receiver startup. Each session showed two more gray transitions, rendered 60.2–60.3 FPS and returned to idle.
- Four further paired sessions negotiated 5.1 and 7.1 Opus in ordinary and high quality. The Windows receiver decoded both test tones in every session and rendered 60.0–60.1 FPS.
- The real Windows qWAVE DLL accepted and removed two video flows and one audio flow from the Ethernet Host to the M367FC on Wi-Fi. A temporary tablet UDP listener received all nine markers sent before, during and after registration. The generated audit executable supports this probe with `candidate.exe video TABLET_IPV4 0 LISTENER_PORT 1 system`, or `audio` for the audio traffic class. This probe observes successful OS registration and packet delivery. Measuring the DSCP bits on the wire and playing a complete paired candidate stream over this route remain open.
- For both media classes, a native dual-mode Winsock socket returned to connectionless mode with its original local port after fixture acceptance, fixture rejection and a real system qWAVE call. Two independent IPv4 loopback peers could both send and receive through the same socket after each attempt. An already-connected socket also kept its original peer across both matching and different registration destinations. The real qWAVE DLL returned error 1168 for the mapped loopback route. These checks prove socket recovery and the fixture proves the accepted registration contract. Real mapped-path DSCP tagging and paired LAN playback remain open. The verifier saves the native results in `mapped-recovery.json` beside `replay.json`.

The installed Host currently uses an IPv4 listener. The isolated Host can bind a native IPv6 address. See the separate [ENet control-channel verification](../control-qos/README.md). These tests left the installed suite in place.
