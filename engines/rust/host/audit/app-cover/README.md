# Windows Host application covers

The loopback HTTPS management endpoint `GET /api/covers/{index}` uses the same zero-based index as `GET /api/apps`. It requires the existing management credentials and returns the PNG bytes with the original frame-denial headers. Missing or invalid artwork returns 404. Invalid catalog data, an out-of-range index, and an index above the signed 32-bit limit return 400.

Paired streaming clients still request `/appasset` by application ID. The Rust catalog resolves the file on each request so artwork replaced on disk is visible during the current stream without recalculating its application ID. Missing or invalid artwork uses the bundled fallback for that streaming endpoint. A file that is restored becomes visible again on the next request.

```powershell
python verify.py --source $patchedSunshine --json-include $nlohmannHeaders --cxx $gxx --cargo $cargo --rust-anything $rustAnythingExe --output $scratch
```

RustAnything matched 21 cases against the original `check_app_index`, `getCover`, and PNG signature and path selection functions compiled from the patched Sunshine checkout. The replay checks HTTP status, response length, and checksum. Cases include indexed selection, a leading zero, index overflow, malformed catalog data, an absent or invalid PNG, explicit `box.png`, the exact default box path, the old Steam path, and an absolute custom cover.

The compiled Rust Host was exercised on an isolated loopback port with the existing Windows pairing. The two APIs returned byte-identical PNGs. During playback the test replaced the cover, removed it, and restored it. The management route reported 404 during removal and the streaming route returned the bundled fallback. The application ID stayed stable while the Host was running. After restarting the isolated process, the application opened again with the new artwork. A second run verified four black and white transitions in the native Windows receiver window. The sessions presented at 60.0–60.2 FPS and returned to idle. The pairing state file remained byte-identical.
