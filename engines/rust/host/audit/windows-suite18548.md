# Windows suite 0.2.185.48 candidate

The candidate was built from `6d748bb` and includes directory browsing, mDNS discovery and opt-in IPv4 UPnP in the Rust Host. The test bundle uses Host 0.2.225 and Client 0.2.75 with Qt receiver 6.1.0-piulink.31. The Host version was assigned in the detached build worktree. The Client MSI is reused from the validated 0.2.185.47 candidate.

```text
PiuLink-Windows-0.2.185.48-win-x64.exe
SHA-256 75e68b83efb02192899a97e33d9f6de177e377fa0318a74c394318b2b0e62433
```

The unsigned local bundle passed the offline media checks. Its extracted installer payloads matched 1,015 Host paths and 979 Client paths against the input MSIs. The Rust Host, Rust service, capture helper and Qt receiver matched the binaries staged for testing. The extracted ShareTarget MSIX retained its valid signature. The Host embeds the production activation URL metadata, and the MSI registers the Rust service for automatic startup. The payload contains no Sunshine executable.

## Integrated Host tests

The combined Windows build passed 56 default tests. The native DNS-SD test ran separately and resolved the synthetic service to its registered machine and port. A fresh query after deregistration could not resolve the instance. The production UPnP loopback worker test passed against the isolated SSDP and SOAP fixture. It verified discovery, lease refresh, static fallback and cleanup of owned entries. The authenticated browse and read-only management checks passed against the staged executable on a dedicated loopback port.

The original Windows pairing used a copy of its existing certificate and a private temporary Host profile. An otherwise valid launch with no display lease returned protocol status 403 and left the Host idle. The same pairing received a lease through pinned local TLS and displayed the desktop in 1.960 seconds from receiver startup. The separate grayscale session displayed its first marker in 1.940 seconds. All 56 sample groups across eight SDR levels were accepted. The largest median error and sampled spread were each one color code. The short session reported 60.1 rendered FPS. Both streams returned to idle.

These tests used an isolated loopback Host and the production packaged authorization marker. The computer still runs the previously installed 0.2.185.46 suite. Full installation, restart after Windows boot, discovery and playback from another device, and real-router UPnP or IPv6 pinhole validation remain open.

## Installed upgrade evidence

`apps/windows-suite/Test-WindowsUpgrade.ps1` records a baseline before installing a validated suite. It reads the expected versions and executables from the offline suite check. The installed phase compares those versions and binaries with the running service and confirms that the pairing and profile fingerprints match. The reboot phase also requires a Windows boot later than the installed phase. Each phase uses the same Windows account and a shared evidence file. This tool records results without changing either installation.

```powershell
./apps/windows-suite/Test-WindowsUpgrade.ps1 -Phase Baseline -SuiteCheckDirectory <suite-check-output> -StatePath <evidence.json>
./apps/windows-suite/Test-WindowsUpgrade.ps1 -Phase Upgraded -StatePath <evidence.json>
./apps/windows-suite/Test-WindowsUpgrade.ps1 -Phase Rebooted -StatePath <evidence.json>
```

On the physical machine the baseline confirmed installed 0.2.185.46, an automatic Rust service supervising its worker, and eight paired devices. The installed-phase probe correctly rejected that unchanged installation against candidate 0.2.185.48 and left the baseline evidence intact. Paired rendering after an actual OS reboot is still a separate test.
