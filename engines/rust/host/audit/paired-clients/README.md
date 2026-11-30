# Windows paired client inventory

RustAnything 5.0.2 recorded 14 cases from the Windows `.21-device-access` source. The native driver compiles the legacy and named profile import blocks and `get_all_clients` from `nvhttp.cpp`, with the response produced by `confighttp.cpp::getClients`. The Rust driver uses the production profile migration and response functions. The cases cover empty Boost.PropertyTree collections, mixed formats, device ordering, Unicode names, missing flags and boolean, numeric and string flags. The comparison labels generated IDs by insertion order. It checks that the Rust-generated UUIDs are unique, valid v4 identifiers and survive serialization.

The original import generated a new named entry for every legacy certificate. Rust retains an existing named identity for the same certificate and persists each newly assigned ID once. An explicit disable wins for certificate trust, including when another record contains the same certificate. Unrecognised enable flags deny access. Both differences have dedicated fixture checks.

`profile_test.py` starts the real gated executable on loopback with a temporary Host identity and synthetic client certificates. It checks HTTP authentication, the public fields in the response, accepted and disabled client certificates, on-disk migration, retention of extra fields, restart with the same pairing ID, and recovery after a malformed legacy certificate. It checks that a failed migration leaves the previous file bytes intact. The temporary directory and server are removed on exit.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --openssl OPENSSL.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python profile_test.py --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```
