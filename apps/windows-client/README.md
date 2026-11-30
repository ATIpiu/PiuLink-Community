# PiuLink Windows Client

PiuLink Client is a native Windows viewer/controller for a PiuLink Host. It supports
saved and discovered Hosts, pairing, application launch, embedded interactive streaming, audio,
display selection, codec/bitrate controls, clean disconnect, and abnormal-session recovery.

The MSI and portable distributions include `piulink.exe` for discovery, pairing, streaming,
and automation. See the [Windows CLI guide](../../docs/CLI.md) for usage and examples.

Open **设置 → 窗口模式** to start streaming in a movable window, full screen, or borderless full
screen. In either full-screen mode, **退出全屏** at the top of the video restores the stream's
window without disconnecting. Relative mouse mode can release the pointer with `Ctrl+Alt+Shift+Z`.
The Windows receiver was tested with its existing pairing in all three modes. Clicking the bar from
exclusive and borderless full screen restored a decorated window while the original stream was active.

**键盘与鼠标 → 共享文本剪贴板** enables normal copy and paste of newly copied Unicode text
between the Windows client and an updated Windows Host. The choice is saved per Host for the next
connection. Existing contents are left in place at connection time. The text channel closes with
the paired stream and carries up to 32,768 UTF-16 code units per copy.

## Architecture

- `PiuLink.Client` (WPF) owns profiles, display preparation, pairing UX and session lifecycle.
- The bundled `PiuLink-Moonlight.exe` is the Qt Moonlight engine for manual PIN pairing and
  authenticated application-list retrieval. WPF displays the PIN and launches the headless Qt
  command; the Host-side PIN confirmation remains manual. Qt therefore retains the client
  identity and pairing certificate it uses for these operations.
- `GameStreamHttpClient` follows the same split as the Android client: it owns the persistent client
  certificate, pins the Host certificate, executes the five-stage GameStream pairing exchange, reads
  `serverinfo`/`applist`, and performs authenticated `launch`/`resume` negotiation.
- Pairing and streaming use the same Qt Moonlight identity. WPF prepares the Host display and starts
  the Qt engine's native stream window, so a successful Qt PIN pairing is immediately usable for
  application launch. `PiuLink.Native.dll` remains packaged for the embedded-stream compatibility
  path while the Qt engine is the active end-to-end engine.
- The Windows Qt engine uses the Rust core for connection startup and rollback, RTSP handshake scheduling and request construction, SDP offer generation, video profile selection, RTSP TCP and ENet exchanges, RTSP record encryption and parsing, Opus channel negotiation,
  video packet assembly, audio/video repair, decoder frame tracking and recovery, decoded-frame
  scheduling, audio device recovery timing, SDL audio queue control, and libsoundio channel and
  buffering policy.
  Moonlight C handles parts of the SDP answer and session metadata, opens the legacy ENet connection, and drives the native streaming workers. The bundled ENet library handles UDP reliability. C++ owns
  Qt frame presentation and the embedded compatibility engine. WPF and Qt provide the
  Windows interface. FFmpeg and Direct3D provide the codec and graphics APIs.
  [Frame pacing verification](engine/audit/frame-pacer/README.md) ·
  [Decoder state verification](engine/audit/decoder-state/README.md) ·
  [Audio playback verification](engine/audit/audio-playback/README.md) ·
  [libsoundio verification](engine/audit/soundio-playback/README.md) ·
  [Connection lifecycle verification](engine/audit/connection-lifecycle/README.md) ·
  [Session termination verification](engine/audit/session-termination/README.md) ·
  [RTSP TCP verification](engine/audit/rtsp-tcp/README.md) ·
  [RTSP record verification](engine/audit/rtsp-record/README.md) ·
  [RTSP handshake verification](engine/audit/rtsp-handshake/README.md) ·
  [RTSP ENet verification](engine/audit/rtsp-enet/README.md) ·
  [RTSP request verification](engine/audit/rtsp-request/README.md) ·
  [SDP offer verification](engine/audit/sdp-offer/README.md) ·
  [Opus negotiation verification](engine/audit/opus-sdp/README.md)

The source remains GPL-3.0-only because it incorporates Moonlight components. Corresponding license
and notice files are installed beside the native library.

## Reproducible build

From the repository root on the pinned Windows/MSVC machine:

```powershell
.\apps\windows-client\native-engine\Build-NativeEngine.ps1
.\apps\windows-client\engine\Build-Engine.ps1
dotnet build .\apps\windows-client\PiuLink.Client.sln -c Release
dotnet build .\apps\windows-client\installers\PiuLink.Client.Setup -c Release
```

The native streaming payload is written to `artifacts/windows-engine/PiuLink-Native-0.1.0-x64` and
the Qt Moonlight payload is written to `artifacts/windows-engine/PiuLink-Moonlight-<version>-x64`.
Both are staged into the client package; the MSI is written under
`apps/windows-client/installers/PiuLink.Client.Setup/bin/x64/Release`.

## Physical-host smoke test

The E2E utility uses the same protocol classes as the installed client. The pairing command starts
the protocol request before asking the Host companion to approve the same PIN.

```powershell
dotnet run --project .\apps\windows-client\tests\PiuLink.Native.E2E -c Release -- pair HOST
dotnet run --project .\apps\windows-client\tests\PiuLink.Native.E2E -c Release -- apps HOST
dotnet run --project .\apps\windows-client\tests\PiuLink.Native.E2E -c Release -- dllrun HOST Desktop
```

The diagnostic utility remains available for protocol-level testing. The shipped WPF Client uses the
same protocol implementation through the in-process native DLL and renders the stream in its own main
window.
