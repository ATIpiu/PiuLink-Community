# Windows suite 0.2.185.49 candidate

The offline Windows x64 suite was built from `7959ab6`, with Host 0.2.226 assigned in the detached build worktree. It reuses the verified Client 0.2.75 MSI with Qt receiver 6.1.0-piulink.31. This package includes authenticated current-worker logs, native CSRF handling and opt-in IPv6 UPnP in the Rust engine. See [logs](admin-logs/README.md), [CSRF](admin-csrf/README.md) and [UPnP](upnp/README.md) for their pinned Sunshine replays and deliberate behavior changes.

```text
PiuLink-Windows-0.2.185.49-win-x64.exe
SHA-256 952e977c12533d4964b2580a4f532e5b51e5fa03e65edea0109ccf0978f9eed0
```

The bundle is unsigned and intended for local acceptance. Offline suite verification confirmed the attached MSI payloads, the automatic Rust service, the legacy engine migration guard and identity preservation rules. The extracted ShareTarget MSIX signature was valid. The Host assembly retained the production activation endpoint metadata. The three extracted Rust executables matched the staged binaries.

## Extracted payload acceptance

The extracted Host passed isolated HTTPS checks for CSRF issuance, rotation, origin handling and credential invalidation on restart. The same executable passed authenticated worker logs, legacy import and retained paired TLS, configuration locale, driver metadata and file-browse checks. The IPv6 router tests for this source revision used a loopback SSDP and SOAP fixture. Physical gateway behavior remains open.

Both the Host and Windows receiver in the playback tests came from the bundle. The paired credential and Host identity were copied into a private fixture. A launch without a prepared display lease returned 403 and left the engine idle. With a valid lease, the receiver first showed the desktop fixture at 2.011 seconds from process startup and matched two subsequent shade changes. Authenticated diagnostics showed negotiation start, negotiation acceptance, first frame and session end in order.

The separate 720p60 SDR session first showed the desktop fixture at 2.456 seconds and measured 60.3 rendered frames per second. It matched all 56 sample groups across eight levels, with zero median code-value error and zero within-group spread in the recorded samples. The two sessions returned the isolated Host to idle. These short HEVC loopback results cover grayscale and visible frame rendering on Windows. Tablet playback, sustained motion, HDR and network loss on this package remain open.

## Installed upgrade and reboot

The installed machine still runs suite 0.2.185.46 with the automatic Rust stream service. The read-only upgrade baseline bound the installed identity, eight pairings and critical binaries to this candidate. `Test-WindowsUpgrade.ps1` can use that baseline to verify the installed suite, preserved pairing state and a subsequent Windows boot. The candidate has yet to be installed on this machine. The real Windows and tablet clients still need to reconnect to the installed candidate after the upgrade and reboot.
