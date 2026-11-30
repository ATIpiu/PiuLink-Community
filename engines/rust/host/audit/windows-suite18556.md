# Windows suite 0.2.185.56 candidate

The local Windows x64 development suite bundles Host 0.2.231 from `8fe2565`
and Client 0.2.80 with Qt receiver 6.1.0-piulink.43. It omits a bundled
microphone driver and contains the signed ShareTarget package. The outer EXE
is unsigned.

```text
PiuLink-Windows-0.2.185.56-win-x64.exe
SHA-256 A10252C05E172045C32694BFE78BA515E58E5143C614FFF42F1AE7A61D9BDE64
```

Offline extraction verified the two-package chain, embedded media, upgrade
guard, pairing-state retention rules, Rust service registration and restart
callback. The extracted Host and Client matched all 1,016 and 962 input paths.
The Host, service, capture helper and receiver matched the intended binary
digests. The extracted Host contains the production activation metadata.

The extracted executables streamed HEVC 720p60 twice over loopback with the
existing Windows pairing. WGC and Desktop Duplication both rendered at
60.0 FPS and reproduced the two stereo markers. The ramp used eight SDR
gray levels in both directions. Levels remained distinguishable and
monotonic, with at most one 8-bit level of spread within each sample and
at most one level of difference between capture paths. The Host acknowledged
a live change to 4,600 kbps, exited idle and restored audio and process
priority. The first video packets arrived at 2.417 s and 2.031 s from
receiver startup. The results cover a static SDR chart and normal video
cadence in this loopback setup.

The current installation baseline was suite 0.2.185.51 with nine saved
pairings. The existing M367FC tablet on Android 0.3.314 used its saved card
to open the installed Host's 3840×2160 desktop twice over Wi-Fi and returned
it to idle. Measured tap-to-first-frame times were 1.389 and 4.751 seconds.
On the slower attempt, the tablet logged 3,144 ms for `serverinfo` and
31 ms for the launch request. This baseline targets the installed .51
Host. Upgrading to .56, rebooting Windows and replaying both original
pairings against that installation remain open.
