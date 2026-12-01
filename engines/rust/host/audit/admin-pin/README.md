# Windows management PIN pairing

`POST /api/pin` uses authenticated IPv4 loopback HTTPS, the same Origin and Referer policy as other management writes, and verification of any supplied CSRF token. A valid JSON request contains four ASCII digits as a string and an optional device name of up to 320 UTF-8 bytes. A rejected or mistyped PIN request cannot establish certificate trust. A response of `{"status":true}` means the PIN reached the single outstanding GameStream request. The peer still has to prove possession of its private key and knowledge of the PIN in the remaining exchange. Only then does the Host save the supplied name and certificate.

Standalone Windows instances can opt in with `piulink-stream-host PROFILE HTTP_PORT HOST_NAME --local-pin-admin` while bound to IPv4 loopback, using an independent profile with configured credentials. That management listener serves only PIN and CSRF operations. It consumes the existing one-slot request once and limits the subsequent proof exchange to the earlier of 15 seconds or the existing request expiry. Console approval continues to require the printed nonce. GameStream starts enrolment on the standalone HTTP listener and requires paired mutual TLS for the final pairing confirmation.

The managed profile, the device-access marker, IPv6, and non-loopback addresses prevent the standalone option. The normal gated listener returns `{"status":false}` for a valid legacy PIN submission, matching the pinned Sunshine device-access policy. The Windows WPF pages and CLI already call `SunshineApiClient.SubmitPinAsync`. That method now requires a positive status so a deliberate refusal reaches the caller instead of producing a success indication. Installed clients continue to use the PiuLink device-access flow, where the Windows authority handles approval and the authenticated native enrollment API binds the certificate to its SHA-256 owner.

Malformed PINs are rejected consistently with HTTP 400. Sunshine can return HTTP 200 with a false status for a numeric prefix with the wrong length or trailing letters and accepts names beyond the native limit. Rust uses a generic error without request data. A second pairing request arriving while a request is held is rejected by the existing Rust enrollment state. The current streaming-side refusal is XML 400 where the original secondary-request handler uses XML 409. The original has HTTP and HTTPS responder branches. The Windows Rust Host keeps the existing HTTP start and the paired TLS confirmation.

## Verification

From `engines/rust/host`, run the differential with the patched Sunshine source selected by PiuLink and exercise a built Host on a free loopback port.

```powershell
python .\audit\admin-pin\verify.py --source <pinned-Sunshine> --json-include <nlohmann-single-include> --cxx <UCRT-g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <scratch-directory>
python .\audit\admin-pin\wire_test.py --host <host-exe> --openssl <openssl.exe> --port <free-loopback-port>
```

RustAnything 5.0.2 matched 14 original and Rust response codes, status values, response headers, held response decisions and device names. The original executable compiles extracted `savePin` and `nvhttp::pin` with synthetic request and responder objects. Three direct comparisons capture the deliberate validation changes. On Windows, the disposable Host executable and an OpenSSL-based client exercised actual HTTPS management authentication, origin and CSRF checks, malformed input, a competing client certificate, one-time consumption, incorrect PIN rejection, the complete pairing exchange, paired mutual TLS and profile persistence across restart. A separate gated run verified the legacy refusal and continued native enrollment using synthetic certificates. No Windows service, installed package, physical client or live media stream is part of this test.
