# Windows Host dual stack

The installed Rust Host reads Sunshine's existing `address_family` and `bind_address` settings for HTTP, paired HTTPS, and RTSP. An absent or unrecognized family keeps the original IPv4 default. `address_family=both` without a bind address opens a Windows IPv6 listener with IPv4 reception enabled. An explicit numeric address restricts the listener to that endpoint and must match the configured socket family. The standalone `PIULINK_BIND_ADDRESS` override continues to select one concrete local address. The management listener stays on IPv4 loopback.

The Host converts IPv4-mapped TCP endpoints to IPv4 before authorization, launch URL generation, and media setup. Native IPv6 keeps the interface scope for launch, prepared authorization and RTSP/media source matching. IPv6 calls report Sunshine's IPv4 `LocalIP` placeholder for client discovery. The single-session Rust Host binds the three UDP streams to the concrete local address accepted by authenticated HTTPS, which selects the correct source on a multihomed Host without changing the UDP port offsets. The direct invitation forwarder targets the same numeric loopback destination for TCP and UDP and defaults to `127.0.0.1`. This default remains reachable with the dual-stack wildcard or ordinary IPv4 wildcard bind. Choosing an explicit bind outside the forwarder's address requires configuring the corresponding route.

The Windows RustAnything verifier reads Sunshine git objects at `14ffa6fdaa53f7b51512be2b3d24f3939695403c` and ENet at `c7353c059373f8d3fc83d451f8f1a477be3dc94e`. Its 67 cases comprise 35 bind configurations, 30 address literals and two live connections. The native bind fixture exercises Boost TCP and ENet UDP on ephemeral ports. The Rust fixture uses the production TCP listener. Both rejected explicit addresses in the wrong socket family. The two live clients connected to a Windows dual-stack TCP listener over IPv4 and IPv6 loopback. Both accepted sockets' local and peer endpoints normalized to the requested family and address.

`normalize_address`, `addr_to_normalized_string`, and `addr_to_url_escaped_string` are invoked separately by the native fixture. The Rust fixture uses `HostAddress::from`, the listener address formatter, `advertised_ipv4`, and the same `with_port` formatting used by the authenticated launch response. Each endpoint check independently parses its normalized text and complete RTSP URL, checking the actual address family, binary address, numeric scope, IPv6 brackets, port and the discovery `LocalIP`. Examples include `::ffff:c000:0208` → `192.0.2.8:48010`, a mapped address with a redundant scope, and `fe80::1%4294967295` → `[fe80::1%4294967295]:48010`.

RustAnything reported **62 of 67 exact text matches** with no skips. The other five are valid alternate spellings for IPv4-compatible, translated or ISATAP IPv6 addresses. For instance, Winsock emits `[::192.0.2.8]:48010` where Rust emits `[::c000:208]:48010`. The verifier asserts each exact pair and checks identical IPv6 bytes, scope and port in both outputs. A spelling discrepancy on any other fixture fails verification. The differently scoped cases use numeric indices as inputs. The live connections run on loopback.

```powershell
python .\audit\dual-stack\verify.py --source <pinned-Sunshine> --enet <pinned-enet> --boost <boost-include> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
cargo test --release --locked --bin piulink-stream-host
$env:PIULINK_TEST_OPENSSL = '<path-to-openssl.exe>'
cargo test --release --locked --bin piulink-stream-host paired_and_unpaired_https_over_both_families -- --ignored
```

The Windows suite passed 49 normal tests. The new tests use actual sockets to check IPv4-only selection, both TCP families, encrypted RTSP over both families, and the source addresses of audio, video and control UDP packets. The separate wire fixture generated disposable certificates and exercised the production HTTP and HTTPS handlers over both families. It verified paired HTTPS and rejection of an unpaired certificate. Scope encoding and prepared-grant checks use representative interface indices. The installed service, firewall, and device profiles were untouched. Paired rendering over IPv6 on a separate machine, app-to-app P2P rendering, and acceptance after installation remain pending.

After integrating ENet control QoS, mapped-address qWAVE recovery and the management endpoints, 50 default Host tests passed. The separate paired and unpaired HTTPS test and the executable's authenticated read-only management checks also passed. The original Windows pairing streamed with the final Host executable on explicit IPv4 and IPv6 loopback listeners. IPv4 first visible frames were 2.049, 2.021 and 2.479 seconds after receiver startup. IPv6 first visible frames were 2.011, 2.191 and 2.014 seconds. Each successful trial matched two more grayscale changes and returned to idle. An initial IPv4 attempt received video packets but missed the visible marker before timeout. The cause of that attempt was undetermined. The paired loopback results use separate explicit listeners. The simultaneous dual-stack proof comes from the socket and wire tests above.

## IPv6 video batch send

Windows video sends now pass both matching IPv4 and IPv6 source/destination pairs to the common Winsock sender. The IPv6 path supplies `IPV6_PKTINFO` and retains the scope of the destination. Equal-sized packets can use UDP segmentation. The existing per-datagram sender remains the fallback for a rejected native request or unequal packet sizes.

The offline tests `ipv6_sockaddr_preserves_flow_and_scope` and `udp_segment_spans_preserve_packet_order_and_reject_out_of_bounds` cover address conversion and the packet span layout. Build the release unit-test executable with `cargo test --locked --release --bin piulink-stream-host --no-run`, copy it into a Windows Sandbox, and run the socket test there.

```powershell
& $hostTestExe --ignored --nocapture windows_sandbox_ipv6_video_batch_preserves_source_packets_and_fallback
```

The guest test verifies received source address and port, packet bytes and order, Windows support for segmented IPv6 send, and the unequal-size fallback. It uses only ephemeral sockets within the guest and reports whether Windows accepted UDP segmentation.
