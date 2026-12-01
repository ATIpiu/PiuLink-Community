# Windows suite 0.2.185.52 candidate

The local x64 development suite contains Host 0.2.229 from `edee5ca` and Client
0.2.76 with receiver 6.1.0-piulink.41 from the source represented by `f6ba02a`.
The suite uses the existing microphone installation and includes the signed
ShareTarget package. The outer EXE is unsigned.

```text
PiuLink-Windows-0.2.185.52-win-x64.exe
SHA-256 53815EAB391C1C2C44A949391D27ECFD572C0FFE8A94930C14DCE443549065F5
```

Offline extraction checked the attached installer tables, service registration,
Sunshine migration guard, persistent identity rules and restart callback. The
extracted Host matched all 1,016 files from the inputs and the Client matched
all 962 files. The packaged streaming executable, capture helper and receiver
matched the tested builds by SHA-256.

The extracted Host and receiver used the existing Windows pairing in an isolated
loopback session. A launch without a display lease returned 403 while idle. With
the lease, HEVC 720p60 rendered at 60.1 FPS and both stereo markers matched.
The first video packet arrived 1.841 seconds after receiver startup. The Host
confirmed the 4,600 kbps live rate change and returned to idle, restoring the audio
output roles, format and process priority.

The upgrade baseline recorded suite 0.2.185.51, Host 0.2.228, Client 0.2.75 and nine
paired devices. The Rust service was running and no Sunshine service or legacy
engine file was present. The baseline captured pairing and configuration
fingerprints and the candidate payload digests. Installation, an actual Windows
reboot, and original-pairing playback on Windows and the physical tablet after that
reboot remain open for this candidate.
