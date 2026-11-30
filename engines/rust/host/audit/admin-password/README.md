# Windows management password rotation

`POST /api/password` uses the existing IPv4 loopback HTTPS listener, Basic authentication and write-origin gate. The standalone profile accepts Sunshine's JSON fields `currentUsername`, `currentPassword`, `newUsername`, `newPassword` and `confirmNewPassword`. An omitted or empty new username uses the submitted current username. The original ASCII case-insensitive username comparison and reversed uppercase SHA-256 verifier format remain compatible with imported profiles. The Host draws a fresh 16-character salt using the system RNG and saves only the verifier. A profile writer lock serializes credential rotation with pairing writes and detects stale concurrent changes before committing.

The Rust endpoint rejects first-run setup without an existing authenticated administrator and denies usernames that the Basic parser or native credential reader cannot use. As on other management writes, a supplied CSRF token must be valid for the current credential generation. An origin-rejected request cannot use a token to override that decision. Password errors are returned without reflecting request contents. If Windows refuses atomic state replacement, the request fails and the previous credentials and pairings remain usable. This differs from Sunshine's `savePassword` path, which ignores the return value of `save_user_creds`.

Installed profiles return `409` after authentication and the write-origin check. This also applies when the explicit profile entry point resolves to the installed profile. The existing WPF Host and CLI authenticate with the canonical Windows Credential Manager target `ATIPiu Labs/PiuLink Host/Sunshine control`, while the stream worker verifies `state.json`. Changing only the verifier would disconnect those callers. The browser setup and password page are outside the native management endpoint.

To enable installed rotation, confirm that the worker runs with access to the interactive user's canonical Credential Manager entry. Serialize credential writes under the existing profile lock, check that the current vault credential matches the active verifier, and stage a pending verifier before writing the new secret to the same vault target. Commit the verifier by atomically replacing the profile. A request or restart that finds a pending verifier must reconcile it with the canonical vault first, including interruption on either side of the vault write. The WPF Host must refresh cached credentials from the vault when using a rotated account, and the credential repair path must cooperate with rotation. The CLI already reads the vault on each invocation. Validate interrupted vault/profile writes and native Host and CLI access against a synthetic target before enabling managed rotation.

## Verification

From `engines/rust/host`, run the pinned-source differential and the disposable Windows profile test with the gated Host executable and `piulink-device-access.required` marker staged together.

```powershell
python .\audit\admin-password\verify.py --source <pinned-Sunshine> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
python .\audit\paired-clients\profile_test.py --host <staged-host-exe> --openssl <openssl.exe> --port <free-loopback-port> --check-password --check-csrf --check-configuration --check-pairing-changes
```

The differential compiles extracted `savePassword`, `save_user_creds`, `reload_user_creds`, `check_content_type` and `Hex` from pinned Sunshine. A fixed salt and an in-memory property tree make both executables comparable without real credentials. RustAnything compares authenticated request decisions, stored verifier bytes and retention of the paired root. The wire test covers managed-profile refusal, first-run refusal, file-sharing rollback, simultaneous rotations, real TLS authentication before and after restart, and continuity of an imported client pairing. Both tests use synthetic credentials.
