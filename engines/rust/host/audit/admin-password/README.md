# Windows management password rotation

`POST /api/password` uses the existing IPv4 loopback HTTPS listener, Basic authentication and write-origin gate. The request accepts Sunshine's JSON fields `currentUsername`, `currentPassword`, `newUsername`, `newPassword` and `confirmNewPassword`. An omitted or empty new username uses the submitted current username. The original ASCII case-insensitive username comparison and reversed uppercase SHA-256 verifier format remain compatible with imported profiles. The Host draws a fresh 16-character salt using the system RNG and stores only the verifier in `state.json`. A profile writer lock serializes credential rotation with pairing writes and detects stale concurrent changes before committing.

The Rust endpoint rejects first-run setup without an existing authenticated administrator and denies usernames that the Basic parser or native credential reader cannot use. As on other management writes, a supplied CSRF token must be valid for the current credential generation. An origin-rejected request cannot use a token to override that decision. Password errors are returned without reflecting request contents. If Windows refuses atomic state replacement, the request fails and the previous credentials and pairings remain usable. This differs from Sunshine's `savePassword` path, which ignores the return value of `save_user_creds`.

The installed Host changes the same Windows Credential Manager target already used by the WPF Host and CLI, `ATIPiu Labs/PiuLink Host/Sunshine control`. The worker must be able to read a credential in its Windows user context that matches the current profile before it stages any change. Rust reads and writes the same generic UTF-16 credential representation with local-machine persistence. The explicit standalone command refuses password writes against the canonical managed profile. The native endpoint excludes the Sunshine first-run and browser password pages.

Once the proposed verifier is persisted next to the active verifier, the Windows vault write commits the operation. The worker then atomically replaces the active verifier and removes the pending entry. If profile replacement fails after the vault commits, the persisted pending entry lets a fresh process authenticate using the verifier that matches the vault. An interruption before the vault changes leaves the old verifier effective. During recovery, a missing or unrelated vault entry blocks administration while pairing state and certificate trust remain available. The live test simulates both worker interruption boundaries within a disposable Windows setup.

The WPF Host refreshes credentials from the vault for each new management action and bypasses legacy Sunshine credential repair for a Rust installation. The CLI continues to read the canonical vault on each invocation. An older WPF process with the former in-memory cache needs to reopen after rotation. An already submitted action can require a retry if it overlaps a rotation.

## Verification

From `engines/rust/host`, run the pinned-source differential and the disposable Windows profile test with the gated Host executable and `piulink-device-access.required` marker staged together.

```powershell
python .\audit\admin-password\verify.py --source <pinned-Sunshine> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
python .\audit\paired-clients\profile_test.py --host <staged-host-exe> --openssl <openssl.exe> --port <free-loopback-port> --check-password --check-csrf --check-configuration --check-pairing-changes
$env:PIULINK_TEST_OPENSSL = '<openssl.exe>'
cargo test --release --locked --bin piulink-stream-host managed_credential_https_recovers_both_sides_of_the_vault_commit -- --ignored --nocapture
```

The differential compiles extracted `savePassword`, `save_user_creds`, `reload_user_creds`, `check_content_type` and `Hex` from pinned Sunshine. A fixed salt and an in-memory property tree make both executables comparable without real credentials. RustAnything compares authenticated request decisions, stored verifier bytes and retention of the paired root. The standalone wire test covers first-run refusal, managed-profile refusal from the explicit command, file-sharing rollback, simultaneous rotations and paired TLS. The managed HTTPS fixture uses the same rotation handler and Windows vault API on an ephemeral port with a disposable profile and unique vault target. It recreates the Host around each interruption, checks both account generations and the original paired identity, and deletes the synthetic vault credential at the end.
