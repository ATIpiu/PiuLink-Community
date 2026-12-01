# Windows suite 0.2.185.47 candidate

The local test bundle was built from `fd69c38` in a detached worktree. Its components are Host 0.2.224, Client 0.2.75 and Qt receiver 6.1.0-piulink.31. Client 0.2.75 was assigned for this test build. The bundle is unsigned and contains the previously signed ShareTarget MSIX.

```text
PiuLink-Windows-0.2.185.47-win-x64.exe
SHA-256 b71043a72cb6c78f65209520db03a96a89b988c36b1949b4f43aa1181a598338
```

The Host MSI passed `Test-IntegratedInstaller.ps1`. The suite's offline extraction matched 1,015 Host paths and 979 Client paths against its input MSI payloads. The extracted Rust Host, Rust service, capture helper and Qt receiver matched the corresponding staging executables by SHA-256. The extracted ShareTarget signature verified, the Host retained production activation URL metadata, and the suite registers `PiuLinkRustStream` for automatic startup. The payload contains no Sunshine executable.

## Staged binaries with the original Windows pairing

An isolated Host bound to loopback with the suite's mandatory access control marker. The fixture copied the existing certificates and pairing to a private temporary profile and assigned disposable local management credentials. The receiver used its existing paired certificate. The paired launch without a prepared display lease received protocol status 403. The candidate stayed idle. The same identity then received a lease through the pinned local management endpoint and rendered the desktop. Subsequent normal trials repeated the same authorization path.

| Trial | Receiver startup to first visible test chart |
| --- | --- |
| Three prepared HEVC 720p60 connections | 2.811, 2.644, 1.962 s |
| Prepared retry after a paired launch denied with 403 | 1.954 s |
| Same denial and recovery using executables extracted from the actual bundle | 2.109 s |
| Grayscale run | 1.969 s |

The grayscale run sampled nine pixels per presentation marker and checked each RGB channel against the source. All 56 presentations across eight grayscale levels (16–240) met the tolerance of five codes per channel. The greatest median blue-channel error and the widest sampled blue-channel spread were both three codes. The receiver reported 60.0 rendered FPS for this controlled run. The source patch and viewer remained unobstructed in the successful runs. Each completed stream returned the isolated Host to idle. These measurements cover the sampled SDR receiver patch over loopback.

The Windows installation remained on 0.2.185.46. This records a candidate build, media checks and isolated streaming. In-place upgrade, SCM startup after a new Windows boot, the paired tablet and long-session HDR/Internet playback of 0.2.185.47 remain open.
