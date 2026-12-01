# Windows socket-local adapter address

The Windows Sunshine pin `14ffa6fdaa53f7b51512be2b3d24f3939695403c` uses `GetAdaptersAddresses(AF_UNSPEC, 0)` and returns the first nonempty hardware address whose unicast address matches the normalized accepted-socket address. See `src/platform/windows/misc.cpp:129–187`, `src/network.cpp:129–144` and `src/nvhttp.cpp:684–717`. Paired HTTPS responses include the hardware address independently of the query's `uniqueid`. That query field still controls the separate pairing-status tag.

The Rust worker starts with the SDK-recommended 15 KB working buffer and bounds growth, retries and record traversal. [Microsoft GetAdaptersAddresses reference](https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getadaptersaddresses)

Run the read-only comparison on Windows with x64 MSVC, Python, Rust, Cargo and RustAnything. Supply at least one current Windows interface address with a physical address. Repeat `--address` to cover additional interfaces. Reports stay in the supplied scratch directory and can include local IP addresses. The CLI output compared by RustAnything contains only a placeholder indicator or a hash.

```powershell
python verify.py --sunshine $sunshine --cargo $cargo --rust-anything $rustAnything --address $local --output $scratch
```

The verifier extracts the pinned C++ address helper bodies and compiles the actual Rust Host adapter and socket-normalization modules. It checks paired and plaintext responses, the IPv4-mapped route, loopbacks and an unmatched address. It reads Windows interface metadata and requires neither a running Host nor a network request. The Rust unit tests separately exercise bounded and malformed buffers, first valid ordering and an IPv6 zone. The pinned C++ string formatting omits the unicast scope, while Rust uses a known socket scope to distinguish otherwise identical IPv6 addresses on different interfaces.

The December 1, 2026 run passed all eight RustAnything cases. The pinned C++ and Rust helpers returned matching nonzero values on the real IPv4, mapped IPv4 and IPv6 cases. Plaintext, loopback and unmatched cases returned the placeholder. The three Host unit tests also passed. A complete paired HTTPS transaction remains a separate integration check.
