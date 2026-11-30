# Windows mDNS discovery

The Rust Host publishes its HTTP listener as `_nvstream._tcp.local` after HTTP, HTTPS and RTSP have bound successfully. The service instance uses the display name and Sunshine's 63-byte label rules. The SRV target uses the Windows machine hostname followed by `.local`. The published port comes from the bound HTTP socket. As in the original Windows publisher, one empty TXT string lets strict DNS-SD resolvers accept the record.

Wildcard binds use the original all-interface registration. Loopback listeners skip publication. For a concrete network bind, the publisher selects its IP Helper interface and supplies that address to DNS-SD. Missing or ambiguous interface information leaves manual address entry available. Registration does not change pairing, HTTPS, or prepared display authorization.

The worker dynamically loads the Windows DNS-SD entry points and starts independently from HTTP serving. It cancels a pending registration on stop or after two seconds. It explicitly deregisters a completed registration on normal Host shutdown and waits up to 500 ms in the worker. Host shutdown waits at most 650 ms for the worker. A late callback retains its request data, and Windows also deregisters records automatically when the process exits. [Windows registration](https://learn.microsoft.com/en-us/windows/win32/api/windns/nf-windns-dnsserviceregister) · [Windows deregistration](https://learn.microsoft.com/en-us/windows/win32/api/windns/nf-windns-dnsservicederegister)

## Validation

The RustAnything reference compiles the pinned Sunshine `network.cpp` instance-name function and the Windows publisher's original registration and deregistration code. All 156 cases matched. The DNS functions are fixtures so replay compares request metadata and state transitions independently from the machine's DNS service. Cases cover empty names, punctuation, spaces, label length boundaries, Unicode, two advertised ports, synchronous registration and deregistration failures, asynchronous callback failures and absent registration instances.

```powershell
python .\audit\mdns\verify.py --source <pinned-Sunshine> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
cargo test --release --locked --bin piulink-stream-host
cargo test --release --locked --bin piulink-stream-host windows_registers_resolves_and_removes_an_ephemeral_service -- --ignored
```

The Windows wire test publishes a unique synthetic name on an ephemeral port. It resolves the published port and hostname through the real Windows DNS-SD API, shuts down the publisher, and checks that a fresh two-second resolve does not find the instance. All 52 normal Host tests passed, including loopback suppression, IP Helper interface lookup, cancellation and a late callback. The release binaries also built. These tests run separately from the installed Host. Discovery across another physical LAN device and installer acceptance remain open.
