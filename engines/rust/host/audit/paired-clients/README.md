# Windows paired client inventory

RustAnything 5.0.2 recorded 14 cases from the Windows `.21-device-access` source. The native driver compiles the legacy and named profile import blocks and `get_all_clients` from `nvhttp.cpp`, with the response produced by `confighttp.cpp::getClients`. The Rust driver uses the production profile migration and response functions. The cases cover empty Boost.PropertyTree collections, mixed formats, device ordering, Unicode names, missing flags and boolean, numeric and string flags. The comparison labels generated IDs by insertion order. It checks that the Rust-generated UUIDs are unique, valid v4 identifiers and survive serialization.

The original import generated a new named entry for every legacy certificate. Rust retains an existing named identity for the same certificate and persists each newly assigned ID once. An explicit disable wins for certificate trust, including when another record contains the same certificate. Unrecognised enable flags deny access. Both differences have dedicated fixture checks.

`profile_test.py` starts the real gated executable on loopback with a temporary Host identity and synthetic client certificates. It checks HTTP authentication, the public fields in the response, accepted and disabled client certificates, on-disk migration, retention of extra fields, restart with the same pairing ID, and recovery after a malformed legacy certificate. It checks that a failed migration leaves the previous file bytes intact. The temporary directory and server are removed on exit.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --openssl OPENSSL.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python profile_test.py --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

## Pairing changes

The native management path supports updating enable flags, unpairing an exact device ID and clearing all pairings. Nine additional RustAnything traces compare the modified Sunshine state transitions and resulting client lists. The complete replay passes 23 cases.

Run the profile test with `--check-pairing-changes` to exercise the same paths in the compiled gated Host. It verifies authentication and origin checks, byte-for-byte persistence on rejected changes, certificate denial after disable or removal, re-enabling the same certificate, rejection on a TLS connection opened before revocation, invalidation of a previously prepared launch, persistence across a Host restart, and clearing the disposable profile.

The original Sunshine management handler stopped all streams when it disabled a client. Rust stops sessions and clears pending launch and display authorization for the affected certificate. Clearing all pairings stops every session. An active revoked client receives the original GameStream graceful termination code over the encrypted control channel before the media connection closes. The Windows Host's device removal includes disabled records. For a duplicate certificate, it removes enabled entries first to preserve the denial until the last copy is removed.

An isolated Host loaded a copy of the existing Windows pairing profile. The original Windows receiver played a 720p HEVC desktop, kept playing and delivered F15 after an unrelated pairing was disabled, then received the graceful termination record when its own pairing was disabled. Re-enabling the same certificate allowed a second desktop session. Removing that pairing during playback sent the same termination record and denied the next connection. The two sessions reported 59.6 and 58.9 rendered FPS. Every other copied pairing was retained and the installed Host's original profile bytes matched before and after the trial.
