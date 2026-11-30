# Windows application catalog

The Rust Host imports the existing Windows engine's `config/apps.json` at first start when its own profile has no catalog. A fresh profile starts with the two applications and the original box art from Sunshine. The authenticated management API presents the stored settings with legacy string options converted. The GameStream API exposes names, IDs and PNG artwork to a paired peer. While a catalog edit contains invalid JSON, the management API reports the error and the native client can continue using the last successfully loaded catalog.

Windows RustAnything 5.0.2 recorded 59 cases using the modified Sunshine source. The driver uses the original environment expansion, image validation, SHA-256, CRC-32, ID collision selection and management option conversion. It checks the returned image bytes by digest as well as the titles, IDs and settings. Explicitly selecting `box.png` includes its digest in the Windows ID. Leaving the image field empty or choosing an invalid PNG uses the same picture but omits the digest. The source for the bundled artwork and Windows default catalog is Sunshine revision `14ffa6fdaa53f7b51512be2b3d24f3939695403c`, under `src_assets/common/assets` and `src_assets/windows/assets`. The Steam artwork notice is in `../../assets/NOTICE`.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --check-catalog --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

Seventeen cases cover the original config.cpp option parser, global_prep_cmd conversion and process.cpp composition with per-app commands. These include multiline lists, comments, duplicate settings, opt-out forms, environment expansion, missing undo and malformed configuration. An additional Rust test preserves literal # and brackets in quoted command strings. On first installed startup the Host copies the legacy sunshine.conf into the private Rust profile if the file is missing. Later starts read the profile copy. A malformed preparation list fails startup without replacing the file.

The profile test queries the actual management endpoint and paired GameStream endpoints. It checks both bundled covers byte for byte, duplicate titles, escaped XML, the default cover for an unknown ID, and recovery after a malformed edit. It requests a desktop launch with the previous Rust ID and verifies the running application now reports the original Sunshine ID. Select a loopback base port with TCP offsets −5, 0, 1 and 21 and UDP offsets 9, 10 and 11 available. Desktop-only entries can start a stream under their own application IDs. Launching an entry with a command or preparation steps and resuming a retained application are covered in the [Windows lifecycle checks](../app-lifecycle/README.md).


The replay also compares the effective `stream_audio` flag from the original Windows `parse_config` and `bool_f` implementations against the setting used by the Rust media worker. The 22 additional profiles cover explicit true and false values, legacy strings containing `1`, mixed case, unrecognized values, an empty setting, a comment and conflicting duplicates. A missing setting enables streaming audio. The original comparison is case-sensitive (for example, `on` enables audio and `ON` disables it).

## Application changes

The local authenticated management endpoint accepts `POST /api/apps` to add or replace an entry and `DELETE /api/apps/{index}` to remove one. Saves sort entries by name and omit empty command lists. Rust checks the resulting launch definitions before atomically replacing the catalog. Updates serialize against other API writers and preserve the order of environment assignments, which can refer to earlier variables. An invalid index or command returns an error with the original catalog intact. The original Sunshine save can report success for an out-of-range update. Rust returns 400 for that case.

```powershell
python verify_changes.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything matched all 23 recorded catalog changes and rejections using the original release-mode handlers as the reference for entry transforms. The existing `--check-catalog` profile test also checks basic authentication, cross-origin rejection, malformed launch fields, concurrent additions, and the paired client's immediate list readback. Use a staged Host with the codec runtime so the legacy Desktop launch in that test can start a session.

A Windows receiver using its existing pairing launched a newly added entry at 720p60. An edit during playback preserved the active application ID. After restarting the isolated Rust Host, the same saved pairing listed and launched the edited entry. Deleting it during playback preserved that session until disconnect and removed the entry from subsequent reads. The receiver reported 59.7 and 59.8 rendered FPS. Both disconnects returned to idle.
