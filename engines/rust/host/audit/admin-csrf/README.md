# Windows native admin CSRF

The IPv4-loopback management listener exposes `GET /api/csrf-token` over HTTPS. The request must authenticate with the configured Basic account. The JSON response carries `csrf_token`, sets `Cache-Control: no-store`, and denies framing. Each successful request issues a new 32-character token using OS randomness and the original alphabet. Tokens expire after one hour and are lost at Host restart.

The current exact local Origin and Referer policies also apply to token issuance and to prepared display and device access mutations. The native Host and CLI can continue sending authenticated writes without a token. When a write supplies `X-CSRF-Token`, the Host validates it after authenticating and checking the origin. The token is bound to the configured credential generation and compared in constant time.

The original browser code also accepts query-string tokens and lets a valid token override a foreign origin. The Rust management listener keeps its existing native origin restrictions. It recognizes only the token header and sends no CORS permission. Credential changes invalidate outstanding tokens issued under the previous account state.

## Verification

RustAnything recorded and replayed 72 matching cases using the pinned Sunshine token generation and stored-token validator. A deterministic alphabet source and monotonic clock make the fixture check single-account issuance, rotation, absent or wrong tokens, another client, and expiration at, before, and after one hour. The Rust Host suite passed all 57 normal tests, including the credential generation and expiration test.

The Windows wire test uses disposable HTTPS credentials and an isolated IPv4 loopback listener. It verified authenticated issuance, no-store and framing headers, rejected foreign origins with a valid token, blocked token-only requests, and confirmed rotation, credential generation and restart invalidation. Native configuration, pairing, prepared display and device access requests kept their existing behavior.

```powershell
python .\audit\admin-csrf\verify.py --source <pinned-Sunshine> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
cargo test --release --locked --bin piulink-stream-host
python .\audit\paired-clients\profile_test.py --host <staged-host-exe> --openssl <openssl.exe> --port <free-loopback-port> --check-csrf --check-configuration --check-pairing-changes
```

The wire fixture expects the staged executable beside a test-only `piulink-device-access.required` marker. Run with disposable `LOCALAPPDATA` to isolate recovery state. The test did not change an installed Host, service, or firewall.
