# Windows Host dual stack

The installed Rust Host reads Sunshine's existing `address_family` and `bind_address` settings for HTTP, paired HTTPS, and RTSP. An absent or unrecognized family keeps the original IPv4 default. `address_family=both` without a bind address opens a Windows IPv6 listener with IPv4 reception enabled. An explicit numeric address restricts the listener to that endpoint and must match the configured socket family. The standalone `PIULINK_BIND_ADDRESS` override continues to select one concrete local address. The management listener stays on IPv4 loopback.

The Host converts IPv4-mapped TCP endpoints to IPv4 before authorization, launch URL generation, and media setup. Native IPv6 keeps the interface scope for launch, prepared authorization and RTSP/media source matching. IPv6 calls report Sunshine's IPv4 `LocalIP` placeholder for client discovery. The single-session Rust Host binds the three UDP streams to the concrete local address accepted by authenticated HTTPS, which selects the correct source on a multihomed Host without changing the UDP port offsets. The direct invitation forwarder targets the same numeric loopback destination for TCP and UDP and defaults to `127.0.0.1`. This default remains reachable with the dual-stack wildcard or ordinary IPv4 wildcard bind. Choosing an explicit bind outside the forwarder's address requires configuring the corresponding route.

RustAnything recorded and replayed 46 cases on Windows. The reference compiles the original Sunshine option selection, address normalization and `LocalIP` branch. It exercises the original Boost RTSP-family bind and the pinned ENet Windows resolver and bind against ephemeral sockets. Explicit configurations that try to bind an IPv4 address using the `both` family or an IPv6 address using the `ipv4` family were rejected by the original and candidate. The endpoint fixtures include IPv4-mapped IPv6, native IPv6 and numeric link-local scopes.

```powershell
python .\audit\dual-stack\verify.py --source <pinned-Sunshine> --enet <pinned-enet> --boost <boost-include> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
cargo test --release --locked --bin piulink-stream-host
$env:PIULINK_TEST_OPENSSL = '<path-to-openssl.exe>'
cargo test --release --locked --bin piulink-stream-host paired_and_unpaired_https_over_both_families -- --ignored
```

The Windows suite passed 49 normal tests. The new tests use actual sockets to check IPv4-only selection, both TCP families, encrypted RTSP over both families, and the source addresses of audio, video and control UDP packets. The separate wire fixture generated disposable certificates and exercised the production HTTP and HTTPS handlers over both families. It verified paired HTTPS and rejection of an unpaired certificate. Scope encoding and prepared-grant checks use representative interface indices. The installed service, firewall, and device profiles were untouched. Paired rendering over IPv6 on a separate machine, app-to-app P2P rendering, and acceptance after installation remain pending.
