# Windows application catalog

The Rust Host imports the existing Windows engine's `config/apps.json` at first start when its own profile has no catalog. A fresh profile starts with the two applications and the original box art from Sunshine. The authenticated management API presents the stored settings with legacy string options converted. The GameStream API exposes names, IDs and PNG artwork to a paired peer. While a catalog edit contains invalid JSON, the management API reports the error and the native client can continue using the last successfully loaded catalog.

Windows RustAnything 5.0.2 recorded 59 cases using the modified Sunshine source. The driver uses the original environment expansion, image validation, SHA-256, CRC-32, ID collision selection and management option conversion. It checks the returned image bytes by digest as well as the titles, IDs and settings. Explicitly selecting `box.png` includes its digest in the Windows ID. Leaving the image field empty or choosing an invalid PNG uses the same picture but omits the digest. The source for the bundled artwork and Windows default catalog is Sunshine revision `14ffa6fdaa53f7b51512be2b3d24f3939695403c`, under `src_assets/common/assets` and `src_assets/windows/assets`. The Steam artwork notice is in `../../assets/NOTICE`.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --check-catalog --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT
```

Seventeen cases cover the original config.cpp option parser, global_prep_cmd conversion and process.cpp composition with per-app commands. These include multiline lists, comments, duplicate settings, opt-out forms, environment expansion, missing undo and malformed configuration. An additional Rust test preserves literal # and brackets in quoted command strings. On first installed startup the Host copies the legacy sunshine.conf into the private Rust profile if the file is missing. Later starts read the profile copy. A malformed preparation list fails startup without replacing the file.

The profile test queries the actual management endpoint and paired GameStream endpoints. It checks both bundled covers byte for byte, duplicate titles, escaped XML, the default cover for an unknown ID, and recovery after a malformed edit. It requests a desktop launch with the previous Rust ID and verifies the running application now reports the original Sunshine ID. Select a loopback base port with TCP offsets −5, 0, 1 and 21 and UDP offsets 9, 10 and 11 available. Desktop-only entries can start a stream under their own application IDs. Launching an entry with a command or preparation steps and resuming a retained application are covered in the [Windows lifecycle checks](../app-lifecycle/README.md).

## Saved application IDs on Windows

The December 1 offline run matched all 101 RustAnything cases from the Git objects at `14ffa6fd`. The 42 additional cases cover four box-art path forms, an empty environment array, seven environment expansions with nested, missing or escaped parentheses, and 30 raw CRC/index vectors. The CRC vectors include binary input, UTF-8, empty input and the signed 32-bit boundaries. Three cases compare only the raw CRC because C++ leaves `abs(INT_MIN)` undefined. The pinned formatter was measured separately.

The published Windows build uses the relative asset directory `assets`. If image validation returns the literal `assets/box.png`, Sunshine hashes just the title. A bare `box.png`, a dotted or backslash path to the same file, or an existing nested override contributes the image digest. Rust now preserves these distinctions. Lookup also accepts the previous Rust ID for a corrected entry. A catalog with `"env": []` loads as an empty environment override.

| Application title | Raw CRC-32 | Original Windows ID text |
| --- | ---: | --- |
| `Desktop` without artwork | 3336322104 | 958645192 |
| `App-94-^@.g` | 0 | 0 |
| `App-10-1[dV` | 2147483648 | −2147483648 with MSVC x64 /O2 and the isolated GCC -O2 formatter, 2147483648 in the full GCC -O1 reference |

`compiler_ids.py` compiles the original CRC and ID functions for the chosen compiler. Run it from the Visual Studio x64 developer environment for MSVC, with Boost headers accessible under the include directory. It writes the compiler options, revision and raw strings to `receipt.json`. The catalog replay also saves the full reference driver's text in `original-id-text.json`.

GameStream uses zero to report an idle Host. The Rust list publishes positive, unique IDs. The catalog reserves existing positive IDs before allocating indexed IDs to zero, the signed boundary, or a duplicate candidate. Launch and artwork accept the original direct ID, including both sign-boundary spellings. If an old ID already identified multiple entries, lookup preserves the first original match. Rust tests exercise these titles, a collision with an indexed title, preserved old cover IDs, and deterministic reload.

Two Windows Sandbox sessions exercised the real upgrade in an isolated application profile. Each paired Qt once on the earlier Rust Host and saved its advertised ID and artwork. Replacing the Host executable preserved that profile. The same client certificate fetched the old ID's artwork and opened the app by its old ID. Qt resumed that running process and displayed two captured desktop colors at H.264 1280×720/30 using D3D11VA. In the box-art case the custom PNG differed from the built-in fallback and matched on both Hosts.

| Case | ID saved on previous Host | Current published ID | Measured renderer FPS | Matching pixels on two successive colors |
| --- | ---: | ---: | ---: | ---: |
| Exact default box-art path | 1921102828 | 958645192 | 30.512 | 321 / 317 |
| Signed boundary title | −2147483648 | 195305695 | 30.452 | 256 / 305 |

The previous Host SHA-256 was `f5ec0cfd8f327b6090be56bce9878ccf8a3ce4beef853a8a4a7341d8b622ab84`. The corrected Host SHA-256 was `b993039bfcb062d563c3cf01c9db4378ba75c3640ee82b92afa1c9ac824e786d`. Each independent Qt `quit` command reached Host idle in 1.914 and 1.655 seconds respectively. The viewer disappeared in 1.882 and 1.654 seconds. These timings start at the separate CLI process launch. Local receipts are `catalog-old-id-55789.json` and `catalog-old-id-55829.json`.

The reference Windows build sets `SUNSHINE_ENABLE_TRAY=OFF` and compiles with `SUNSHINE_TRAY=0`. The remaining consumer of `get_last_run_app_name` in `src/process.cpp:346` checks for a nonempty last application name and a positive running ID before restoring the display on termination. The application lifecycle audit covers the original guard, Rust session ownership, and Windows SDR restoration after named and empty-title applications exit. See [application lifecycle](../app-lifecycle/README.md#display-restoration-after-the-last-application-exits).

The replay also compares the effective `stream_audio` flag from the original Windows `parse_config` and `bool_f` implementations against the setting used by the Rust media worker. The 22 additional profiles cover explicit true and false values, legacy strings containing `1`, mixed case, unrecognized values, an empty setting, a comment and conflicting duplicates. A missing setting enables streaming audio. The original comparison is case-sensitive (for example, `on` enables audio and `ON` disables it).

## Application changes

The local authenticated management endpoint accepts `POST /api/apps` to add or replace an entry and `DELETE /api/apps/{index}` to remove one. Saves sort entries by name and omit empty command lists. Rust checks the resulting launch definitions before atomically replacing the catalog. Updates serialize against other API writers and preserve the order of environment assignments, which can refer to earlier variables. An invalid index or command returns an error with the original catalog intact. The original Sunshine save can report success for an out-of-range update. Rust returns 400 for that case.

```powershell
python verify_changes.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

RustAnything matched all 23 recorded catalog changes and rejections using the original release-mode handlers as the reference for entry transforms. The existing `--check-catalog` profile test also checks basic authentication, cross-origin rejection, malformed launch fields, concurrent additions, and the paired client's immediate list readback. Use a staged Host with the codec runtime so the legacy Desktop launch in that test can start a session.

A Windows receiver using its existing pairing launched a newly added entry at 720p60. An edit during playback preserved the active application ID. After restarting the isolated Rust Host, the same saved pairing listed and launched the edited entry. Deleting it during playback preserved that session until disconnect and removed the entry from subsequent reads. The receiver reported 59.7 and 59.8 rendered FPS. Both disconnects returned to idle.
