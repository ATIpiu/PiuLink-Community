# Installer and update safety gate

## Streaming engine policy

PiuLink Host now ships its own Rust streaming engine (`piulink-stream-host.exe`) instead of bundling an external Sunshine MSI.

## Safety requirements

Before a bundled component or PiuLink update can be downloaded and executed, the release pipeline must publish a reviewed manifest containing:

- immutable version and HTTPS artifact URL;
- exact SHA-256;
- expected Authenticode signer subject;
- upstream source/tag and license evidence;
- supported unattended arguments and rollback behavior.

The Host must download to a private temporary directory, verify hash and Authenticode status, show the publisher/version to the user, request explicit consent, elevate only the installer process and re-probe health afterward. A web page or mutable “latest” URL is never sufficient authorization to execute a file.

## Build the internal PiuLink MSI

`PiuLink.Host.Setup` uses WiX Toolset 6 to publish a self-contained Windows x64 Host and package it per-machine.

```powershell
dotnet build .\installers\PiuLink.Host.Setup\PiuLink.Host.Setup.wixproj -c Release
```

The resulting unsigned internal installer is under `installers\PiuLink.Host.Setup\bin\x64\Release`. Public distribution remains blocked until PiuLink's MSI and every PE file meet Microsoft Store signing requirements.
