# Linux, macOS & Mobile Diagnostic Playbook

This reference provides platform-specific CLI probes, permission & driver checks, log paths, and multi-endpoint 20-character receipt workflows for Linux, macOS, Android, iOS/iPadOS, and HarmonyOS.

---

## 1. Linux (`piulink-linux-client` & `piulink-linux-host`)

### Linux Client CLI (`piulink-linux-client` / `piulink-linux`)

Pass `--json` (global flag) for structured output:

```bash
# Suite & client environment diagnostics (X11/XWayland, VA-API, audio, local host state)
piulink-linux-client --json diagnose

# Probe Companion TCP port 48011 (Marker 0x02 host fingerprint & TLS reachability)
piulink-linux-client --json probe <host> --port 48011

# Query remote Host display inventory (Marker 0x03 physical/virtual screens & modes)
piulink-linux-client --json displays <host> --port 48011

# Validate and decode a PiuLink P2P invite URL locally
piulink-linux-client --json parse-invite "<invite-url>"

# Verify P2P tunnel setup and decode N headless frames without opening a GUI window
printf '%s\n' "$PIULINK_ACCESS_PASSWORD" | \
  piulink-linux-client --json p2p-stream "<invite-url>" --port 48989 --password-stdin --headless-frames 30

# Manage built-in local Linux Host from the Integrated Suite CLI
piulink-linux-client --json local-host status
piulink-linux-client --json local-host mode desktop    # desktop | niri | headless
piulink-linux-client --json prefs show
```

### Linux Host CLI (`piulink-linux-host`) & Service State

```bash
# Check user systemd service & recent journal warnings/errors
systemctl --user status piulink-linux-host --no-pager
journalctl --user -u piulink-linux-host -p warning -n 40 --no-pager

# Inspect Host state log ($XDG_STATE_HOME/piulink/host.log, default ~/.local/state/piulink/host.log)
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/piulink"
grep -Ei 'error|warn|fail|panic|disconnect' "$STATE_DIR/host.log" | tail -n 40

# Common configuration & verification commands
piulink-linux-host access-password status
piulink-linux-host set-port 48989
```

### Linux Deep-Water Checklist

1. **Player X11 / XWayland Requirement**: `piulink-linux-player` renders via X11/XWayland. Confirm `$DISPLAY` is populated (`echo "$DISPLAY"`) and XWayland is enabled when running inside a Wayland compositor (GNOME, KDE, Niri, Sway).
2. **VA-API & NVENC Hardware Acceleration**:
   - Check `/dev/dri/renderD128` existence and verify the user belongs to the `render` and `video` groups (`id -nG`).
   - Run `vainfo` (Intel/AMD VA-API) or `nvidia-smi` (NVIDIA NVENC) to confirm hardware encode/decode profiles for H.264/HEVC.
3. **Host Session Mode (`desktop` | `niri` | `headless`)**:
   - On physical headless servers without an attached monitor, switch to `headless` mode (`piulink-linux-client local-host mode headless`, default `1920x1080`, up to `32 MP`).
4. **Audio, Microphone & Clipboard**:
   - Remote microphone loopback creates a `pactl` 16 kHz mono virtual source (`PipeWire` / `PulseAudio`).
   - Clipboard sync uses `wl-clipboard` (`wl-copy`/`wl-paste`) on Wayland or `xclip`/`xsel` on X11.
5. **Lock Screen & Idle Inhibitor**:
   - Host auto-unlock uses `loginctl` session unlock and `systemd-inhibit` to prevent sleep during active streams.

---

## 2. macOS (`piulink-mac --cli` & Pure-Rust `PiuLinkHost`)

### macOS Built-In CLI (`/Applications/PiuLink.app/Contents/MacOS/piulink-mac`)

Invoke the unified `--cli` interface directly from the installed application bundle:

```bash
MAC_CLI="/Applications/PiuLink.app/Contents/MacOS/piulink-mac"

# One-shot health verdicts (supports --strict-exit: 0 healthy, 4 degraded, 3 unhealthy)
"$MAC_CLI" --cli doctor --json
"$MAC_CLI" --cli check --json

# Inspect recent sanitized logs, configured ports, and remote Host reachability
"$MAC_CLI" --cli logs --lines 40 --json
"$MAC_CLI" --cli port --json
"$MAC_CLI" --cli probe <host[:port]> --json

# Update base Host port (range 1029..=65514, default 48989)
"$MAC_CLI" --cli set-port 48989

# Self-bootstrap or inspect the embedded piulink-diagnose skill
"$MAC_CLI" --cli skill status --json
"$MAC_CLI" --cli skill install --agent all --json
```

*(Legacy shorthand flags `--check --json`, `--ports`, `--set-port <port>`, and `--probe-host <host>` remain compatible.)*

### macOS Deep-Water Checklist

1. **TCC Privacy Permissions (Screen Recording, Accessibility, Local Network, Microphone)**:
   - macOS Host requires **Screen & System Audio Recording** (ScreenCaptureKit capture) and **Accessibility** (CGEvent keyboard/mouse injection) in **System Settings → Privacy & Security**.
   - After replacing an unsigned `.zip` build of `PiuLink.app`, macOS treats the new binary hash as distinct even when the checkbox appears enabled: toggle `PiuLink` **Off → On** (or remove with `-` and re-add `/Applications/PiuLink.app`) in both **Screen & System Audio Recording** and **Accessibility**, then relaunch `PiuLink.app`.
2. **App Translocation & Quarantine Attribute**:
   - Confirm `PiuLink.app` lives directly in `/Applications/PiuLink.app` (running from `~/Downloads` or a mounted image triggers macOS App Translocation under `/private/var/folders/.../AppTranslocation/`, breaking helper binaries `PiuLinkHost`, `PiuLinkStream`, and LaunchAgent persistence).
   - Inspect quarantine attributes with:
     ```bash
     xattr -l /Applications/PiuLink.app
     ```
     If blocked by Gatekeeper on an unsigned direct build, authorize via **System Settings → Privacy & Security → Open Anyway** (or clear quarantine locally with user approval).
3. **BlackHole 2ch for macOS Host Remote Microphone Loopback**:
   - Client → macOS Host microphone forwarding (`PiuLinkMicrophoneCapture` → `/v1/microphone`) routes incoming voice into **BlackHole 2ch**. Verify `BlackHole 2ch` is installed (`system_profiler SPAudioDataType | grep -i BlackHole`) and selected as the input device in the target macOS app.
4. **External P2P Port Rule & Portable Skill Export**:
   - External P2P direct invites on macOS Host require an access password, enforce base port `48989`, and carry a **2-minute** validity window.
   - Users can export the portable `piulink-diagnose-skill.zip` directly from the macOS PiuLink Diagnostics/Settings view (matching Windows `piulink-diagnose-skill.zip`) or install via `--cli skill install`.
5. **macOS Local Log Directory**:
   - Host & app logs reside under `~/Library/Application Support/PiuLink/` (including `host.log` and `stream-hud.jsonl`, capped at 4 MiB rolling size when Detailed HUD is active).

---

## 3. Mobile & Tablet Clients (Android, iOS / iPadOS, HarmonyOS)

Mobile platforms operate as pure Clients and generate **20-character lowercase hex `receipt` IDs** via one-tap sanitized log upload (`POST /piulink/v1/diagnostics`).

### Where to Upload Diagnostic Logs on Each Mobile OS

| Platform | In-App Navigation Path | Key Included Signals |
| --- | --- | --- |
| **Android / Android TV** | **Settings → Codec, HDR & Super Screen → View Logs → Upload Anonymized Diagnostic Summary** | NDK `AMediaCodec` async hardware decode telemetry, AAudio SPSC ring-buffer status, `connect.*` / `p2p.*` / `transfer.android.*`, 3-state HUD stats. |
| **iOS / iPadOS** | **Settings (Matte) → Bottom → View & Upload Diagnostic Logs** | VideoToolbox & shared Rust receiver events, PiP / Super Screen transitions, **MetricKit** crash & hang diagnostics (`crash.*`, `exit.*`). |
| **HarmonyOS** | **Settings → About / Performance & Debug → Diagnostic Log Upload** | System hardware decoder & SDR→HDR status, WASAPI / USB-IP microphone events, Companion mTLS file transfer & connection codes. |

### Dual-End Joint Upload & Desktop Cross-Correlation

1. **Automatic Joint Upload (`POST /v1/diagnostics/upload`)**:
   - Whenever an Android, iOS, HarmonyOS, Windows, or macOS Client uploads diagnostic logs while the paired Host (Windows, macOS, or Linux) is **online and reachable over Companion `48011` mTLS**, the Client automatically signals the Host to upload its own sanitized Host snapshot with a shared `correlationId`.
   - Ask the user for the **20-character `receipt` ID** displayed after upload (and optionally a screenshot of the **Detailed HUD** overlay during stutter).
2. **Capturing Detailed Stream Logs Before Uploading**:
   - Guide the user to cycle the in-stream **HUD** button (`Off → Simple → Detailed`) while reproducing lag or audio glitches for 15–30 seconds. Detailed HUD records per-second `host_encode_ms`, `avg_decode_ms`, `queue_render_ms`, RTT/jitter, and frame drops (strictly capped at **4 MiB** rolling storage, stopping automatically as soon as Detailed HUD is closed or the stream ends).
3. **Correlating Mobile Receipts with Local Host CLI or Server Query**:
   - If you have shell access to the Host PC, run `piulink-host summary --json`, `piulink-host displays --json`, and `piulink-host stream-log --json` immediately after the mobile failure.
   - If `PIULINK_DIAGNOSTICS_READ_TOKEN` is available, query both receipts together:
     ```bash
     curl -fsS -H "Authorization: Bearer $PIULINK_DIAGNOSTICS_READ_TOKEN" \
       "$PIULINK_DIAGNOSTICS_URL?receipts=<host_receipt>,<mobile_receipt>&priority_only=1"
     ```
4. **High-Frequency Mobile Checks**:
   - **Android Tablet Portrait Super Screen (`1440x2160`)**: Enabled via **Settings → Video → Prefer Portrait Super Screen (1440 × 2160)**. Requires the Windows Host MttVDD virtual display to advertise `1440x2160@60Hz`; if toggling mid-stream prompts a decoder dimension change, accept reconnect once.
   - **Mobile Microphone Silent**: Confirm OS microphone permission is granted to PiuLink, verify Windows Host `piulink-host vdev status --json` (or macOS Host `BlackHole 2ch`), and switch microphone backend between `Auto / WASAPI / USB-IP` if a target game requires a physical USB audio descriptor.
