# Windows IPv4 UPnP stream mappings

The Rust Host reads an explicit `upnp` affirmative setting from `sunshine.conf`. Accepted values are `1`, `true`, `yes`, `enable`, `enabled` and `on`. An IPv4-capable, non-loopback Host also needs its existing device access gate before the worker starts. The worker starts after the GameStream and RTSP listeners bind. Its 120-second refresh uses 3600-second leases and retries with a static lease after a rejected timed lease. A graceful worker stop checks ownership before releasing any mappings it wrote. The Host's management listener remains local.

| GameStream port | Protocol | Offset from Host port | Default |
| --- | --- | ---: | ---: |
| RTSP | TCP | +21 | 48010 |
| Video | UDP | +9 | 47998 |
| Audio | UDP | +11 | 48000 |
| Control | UDP | +10 | 47999 |
| Client HTTP | TCP | 0 | 47989 |
| Client HTTPS | TCP | −5 | 47984 |

IPv4 discovery uses a two-second SSDP receive window. HTTP descriptions, SOAP actions and any supplied URL base stay on the numeric address that answered discovery. The HTTP client bypasses proxies and redirects, limits response size and bounds each request. [UPnP WANIPConnection service](https://upnp.org/specs/gw/UPnP-gw-WANIPConnection-v1-Service.pdf)

The pinned C++ engine renews matching addresses, attempts to delete another client's conflicting mapping and may request permanent mappings after an unrecognized lookup failure. The Rust worker preserves pre-existing static mappings and mappings for other applications. It skips writes after a conflict or an unreadable lookup. Stop cleanup verifies that the destination and original PiuLink/Sunshine mapping description still match before deleting. A router that rewrites the description or becomes inaccessible can prevent that cleanup. The Rust Host accepts affirmative tokens explicitly, so nonnumeric malformed values that merely contain the character `1` do not turn on discovery.

## Verification

From an x64 MSVC developer prompt, use the pinned source and replay tool:

```powershell
python verify.py --source PATCHED_SUNSHINE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything records the original C++ `map_upnp_port` function with a scripted gateway and replays the resulting trace against the production Rust policy. All 72 cases matched across the six port mappings, lookup with no entry or an existing lease and timed/static success or refusal. The verifier records the intentional conflict, unrecognized lookup and authorization differences separately.

The filtered `cargo test --bin piulink-stream-host upnp` tests cover opt-in, listener eligibility, discovery URL validation and the real production worker against an ephemeral Windows IPv4 loopback gateway. The fixture replies to SSDP, serves a description document and handles mapping SOAP actions over loopback. It verifies refresh, static fallback, preservation of a foreign mapping and a pre-existing static mapping, refusal of an unauthorized lookup, cleanup and preservation of a mapping replaced by another owner during runtime. No physical router was contacted.

Physical router behavior and WAN streaming through a mapped port remain open. The legacy Sunshine HTTPS Web UI WAN option is outside this native Host mapping because the Rust management API is a loopback listener. A forced process kill cannot run IPv4 lease cleanup.

## IPv6 firewall pinholes

The same UPnP opt-in and device access gate also enable an IPv6 worker for a dual-stack wildcard listener or a public IPv6 bind. On Windows, it finds preferred local global addresses and selects one per eligible interface, with preference for a stable address. It sends scoped SSDP searches for `WANIPv6FirewallControl:1`. Any link-local responder uses the receiving interface index, including when the description URL carries a zone from the router. HTTP binds to the selected local IPv6 address used as `InternalClient`, and neither DNS nor a router-provided zone can change the dialed address.

Both `FirewallEnabled` and `InboundPinholeAllowed` must be affirmative. The worker sends the same six GameStream ports listed above with numeric TCP and UDP protocol IDs, wildcard remote host and port, and a 3600-second finite lease. Every 120 seconds it reacquires the gateway and renews the exact tuples. It can continue on IPv6 if IPv4 discovery fails. On stop it ceases renewal and lets the leases expire. It does not use old IDs for update or deletion, since a rebooted router may have reused an ID and the protocol exposes no tuple lookup by ID. [UPnP WANIPv6FirewallControl service](https://upnp.org/specs/gw/UPnP-gw-WANIPv6FirewallControl-v1-Service.pdf)

Run the pinned-source IPv6 replay from an x64 MSVC developer prompt:

```powershell
python verify-v6.py --source PATCHED_SUNSHINE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything passed all 54 logical action traces for gateway discovery outcomes, firewall status, port ordering, refused operations and shutdown boundaries. The verifier records a deliberate difference when the firewall reports disabled but pinholes allowed. Sunshine attempts adds while Rust skips the write in that state. Windows loopback tests verify SSDP and HTTP SOAP, exact numeric protocol and lease fields, preservation of an unrelated pinhole, renewal without duplicate tuples, recovery after a refused or malformed reply, cancelable discovery and bounded HTTP. Real Windows multicast discovery, scoped physical router HTTP, router-side leases and paired IPv6 WAN streaming remain unverified.
