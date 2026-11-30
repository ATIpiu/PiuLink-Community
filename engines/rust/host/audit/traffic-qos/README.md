# Windows media UDP QoS

The Rust Host applies the client's ANNOUNCE QoS fields to the media sockets after validating the peer's ping. Nonzero video requests use qWAVE AudioVideo and nonzero audio requests use Voice. The flows are non-adaptive. The Host continues ordinary UDP delivery if the library or registration is unavailable. Stream cleanup removes each flow while its socket is still open and closes its qWAVE handle. The normal loader only searches the Windows system directory. [Windows qWAVE flow registration](https://learn.microsoft.com/en-us/windows/win32/api/qos2/nf-qos2-qosaddsockettoflow)

From an x64 MSVC developer prompt:

```powershell
python verify.py --source PATCHED_SUNSHINE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything compares the original `enable_socket_qos`, address conversions and flow destructor with the production Rust implementation. A fixture DLL records the destination, scope ID, port, traffic class, flags, flow ID and operation order. All 30 traces match for IPv4, IPv6 and link-local IPv6, with QoS disabled, enabled, handle creation rejected, registration rejected and removal rejected. A separate check confirms handle closure for each flow attempt that opened a handle, including a failed registration or removal.

## Windows and LAN validation

- The production Rust candidate and the original Windows pairing ran three 720p60 HEVC desktop sessions on an isolated loopback port. Windows qWAVE rejected every video and audio request for this route with error 1168. The verified visible first frames appeared 1.855, 1.812 and 1.808 seconds after receiver startup. Each session showed two more gray transitions, rendered 60.2–60.3 FPS and returned to idle.
- Four further paired sessions negotiated 5.1 and 7.1 Opus in ordinary and high quality. The Windows receiver decoded both test tones in every session and rendered 60.0–60.1 FPS.
- The real Windows qWAVE DLL accepted and removed two video flows and one audio flow from the Ethernet Host to the M367FC on Wi-Fi. A temporary tablet UDP listener received all nine markers sent before, during and after registration. The generated audit executable supports this probe with `candidate.exe video TABLET_IPV4 0 LISTENER_PORT 1 system`, or `audio` for the audio traffic class. This probe observes successful OS registration and packet delivery. Measuring the DSCP bits on the wire and playing a complete paired candidate stream over this route remain open.

The installed Host currently uses an IPv4 listener. The isolated Host can bind a native IPv6 address. The original IPv4-mapped IPv6 connect/disconnect workaround remains part of the dual-stack porting work. See the separate [ENet control-channel verification](../control-qos/README.md). These tests left the installed suite in place.
