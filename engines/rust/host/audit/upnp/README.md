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

Physical router behavior, WAN streaming through a mapped port, and the legacy IPv6 firewall pinholes remain open. The legacy Sunshine HTTPS Web UI WAN option is outside this native Host mapping because the Rust management API is a loopback listener. A forced process kill cannot run lease cleanup.
