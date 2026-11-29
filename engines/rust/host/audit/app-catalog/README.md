# Windows application catalog

The Rust Host imports the existing Windows engine's `config/apps.json` at first start when its own profile has no catalog. A fresh profile starts with the two applications and the original box art from Sunshine. The authenticated management API presents the stored settings with legacy string options converted. The GameStream API exposes names, IDs and PNG artwork to a paired peer. While a catalog edit contains invalid JSON, the management API reports the error and the native client can continue using the last successfully loaded catalog.

Windows RustAnything 5.0.2 recorded 20 cases using the modified Sunshine source. The driver uses the original environment expansion, image validation, SHA-256, CRC-32, ID collision selection and management option conversion. It checks the returned image bytes by digest as well as the titles, IDs and settings. Explicitly selecting `box.png` includes its digest in the Windows ID. Leaving the image field empty or choosing an invalid PNG uses the same picture but omits the digest. The source for the bundled artwork and Windows default catalog is Sunshine revision `14ffa6fdaa53f7b51512be2b3d24f3939695403c`, under `src_assets/common/assets` and `src_assets/windows/assets`. The Steam artwork notice is in `../../assets/NOTICE`.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --check-catalog --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

The profile test queries the actual management endpoint and paired GameStream endpoints. It checks both bundled covers byte for byte, duplicate titles, escaped XML, the default cover for an unknown ID, and recovery after a malformed edit. It requests a desktop launch with the previous Rust ID and verifies the running application now reports the original Sunshine ID. Select a loopback base port with TCP offsets −5, 0, 1 and 21 and UDP offsets 9, 10 and 11 available. Desktop-only entries can start a stream under their own application IDs. Launching an entry with a command or preparation steps and resuming a retained application are covered in the [Windows lifecycle checks](../app-lifecycle/README.md).
