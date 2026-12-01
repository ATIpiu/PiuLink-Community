# Windows engine configuration and restart

Rust reads the saved options and atomically writes a full configuration after validation. Existing settings round-trip through the management editor, including nested options and unknown keys. The engine keeps its current capture, encoder, input, audio and application preparation settings until restart. A requested restart blocks new launches, acknowledges the local management caller, then drains sessions and restores audio before the worker exits. The installed Windows service supervisor already respawns the interactive worker. A saved output is resolved against the active Windows display inventory at launch. A per-session output has priority when present. An absent saved display falls back to automatic capture.

Configuration saves require an idle Host. Malformed startup settings return an error and preserve the previous file. The management API retains the existing loopback authentication and origin checks.

```powershell
python verify.py --source PATCHED_SUNSHINE --json-include NLOHMANN_INCLUDE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
python ../paired-clients/profile_test.py --host STAGED_GATED_HOST.EXE --openssl OPENSSL.EXE --port AVAILABLE_LOOPBACK_BASE_PORT --check-configuration
```

RustAnything matched 17 original Sunshine read and save cases, including duplicate assignment precedence, multiline commands, mapping data, omitted fields and braced display UUIDs. A Rust test additionally covers multiline JSON objects containing literal comment and bracket characters. The protocol fixture checks rejected saves, origin rejection, durable readback after worker exit and reuse of the existing paired certificate.

An isolated Host used a copy of the existing Windows pairing. After saving a secondary display and the software encoder, the running worker still streamed from output 0 using NVENC. Saving again during that stream returned 409 and preserved the file. The authorized restart resulted in a graceful termination record and a zero exit code. The fixture relaunched the worker. The same Windows receiver reconnected and displayed the desktop from output 1 with the software encoder. The receiver reported 59.7 and 60.2 rendered FPS in the two 720p sessions. This check used loopback and a fixture-managed worker. Windows service-managed replacement and OS reboot remain part of installed-suite acceptance.
