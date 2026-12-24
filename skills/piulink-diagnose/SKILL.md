---
name: piulink-diagnose
description: Stateless CLI diagnostic playbook for external AI agents (Claude Code, Codex, Antigravity, local LLMs) to troubleshoot PiuLink client and host connection, streaming, pairing, and display issues, prioritize ERROR/WARN log signals without dumping raw logs, query uploaded anonymized diagnostic receipts for multi-endpoint correlation, and safely upload anonymized app-only logs only after explicit user consent.
---

# PiuLink Stateless AI Diagnostic Playbook

> **给用户的说明（中文）**：遇到连接、黑屏、锁屏、卡顿、服务异常或端口问题时，可以让 AI 使用本 Skill 进行无状态一键排查与修复。本 Skill 遵循**只看关键报错（ERROR/WARN）不贴整份全量日志**原则，支持结合**电脑端 + 手机端/另一端**的脱敏回执编号进行多端联合排查，并内置**自动上传脱敏诊断日志**功能——在执行实际上传前，AI **必须先通过 `--dry-run` 展示即将发送的完整内容并征求你的明确同意，由你检查确认不包含任何个人隐私信息后才会提交**。

Use this skill whenever the user asks you to diagnose a PiuLink streaming, connection, pairing, custom-port, service, or display issue, inspect uploaded diagnostic receipts, or submit anonymized diagnostic logs.

## Quick Install / Self-Bootstrap from CLI

`piulink.exe` (Client) embeds this exact `SKILL.md`. You can inspect or install it into common AI agent skill directories directly from the Client CLI:

```powershell
# Print the embedded SKILL.md
& $client skill show

# Check installation status across Claude Code, Codex, Cursor, and universal (~/.agents)
& $client skill status --json

# Install for all supported agents (or pass --agent claude|codex|cursor|agents, or --path <dir>)
& $client skill install --json
```

## Core Design Principles

1. **Stateless Single-Shot CLI**: Every `piulink` and `piulink-host` diagnostic command runs once, mutates no persistent state, holds no background daemon session, and returns structured JSON (`--json`) with deterministic exit codes:
   - `0`: Command succeeded (note: `piulink-host doctor` and `piulink-host check` return `0` after collecting the diagnostic snapshot — always inspect the JSON fields such as `snapshot`, `localAccessRunning`, and `ready` to judge health)
   - `1`: Operation or execution failure (also returned by `piulink-host probe` when unreachable and `piulink-host repair-desktop` on failure)
   - `2`: Client (`piulink.exe`) `probe` unreachable, `tunnel` UDP bind failed, or non-interactive `upload-logs`/`diagnose --upload` paused pending explicit `--yes` user confirmation
   - `64`: Invalid arguments
   - `130`: Cancelled by user (`piulink.exe` Ctrl+C)
2. **ERROR/WARN First — Keep Outputs Compact**:
   - Focus directly on structured state fields (`status`, `check`, `doctor`, `tunnel`, `stream-stats`) and filter local or uploaded logs to **ERROR / WARN / failure events** (`error`, `warning`, `*_failed`, `connect.*`, `crash.*`) plus key environment/state fields.
   - For mobile/secondary devices or non-CLI platforms, guide the user to click **「上传诊断日志」 (Upload Diagnostic Logs)** in PiuLink settings and share the **20-character `receipt` ID**.
3. **Multi-Endpoint Cross-Check (多端联合诊断)**:
   - Streaming, pairing, P2P/tunnel, black-screen, and stutter issues often cannot be diagnosed from one machine alone (e.g., PC Host logs look normal while the mobile Client hits a TLS/NAT/timeout failure, or vice versa).
   - Whenever possible, correlate **both ends** (e.g., PC Host + Android/iOS/HarmonyOS/macOS/Windows Client) using local CLI probes and/or their uploaded 20-character `receipt` IDs.
4. **Privacy First (Zero Secrets / Zero PII)**:
   - Keep shared reports and upload descriptions strictly to anonymized metadata (`schema`, `platform`, `version`, coarse `[env: OS | Cores | Display/GPU]`, and allowlisted/scrubbed event codes), keeping personal hostnames, IP addresses, usernames, passwords, PINs, pairing keys, bearer tokens, and invite links local.

## Locate Binaries

On Windows (installed suite):

```powershell
$client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
```

When running directly from a source checkout:

```powershell
# Host CLI (pure Rust)
cargo run --manifest-path apps/windows-host/rust-host/Cargo.toml --release --bin piulink-host -- check --json
# Client CLI
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- diagnose --json
```

## Step 1 — Run Targeted Read-Only Stateless Probes (ERROR/WARN First)

Run only the probes relevant to the reported symptom first, without modifying configuration:

- **Client machine** (safe: returns version, coarse env, saved host count, HUD telemetry, trace status, and recent anonymized events — keeping hostnames and IPs local):
  ```powershell
  & $client doctor --json        # one-shot summary: version, saved hosts, latest HUD, stream-stats, ERROR/WARN, trace
  & $client status --json
  & $client diagnose --json
  & $client hud-log --lines 20 --json   # recent decoded widthxheight, codec, fps, bitrate, RTT, encode/decode/queue ms
  & $client stream-stats --json  # recent stream/decode/fps/bitrate events
  & $client trace status --json  # inspect or toggle detailed per-second stream trace (on|off|status)
  & $client tunnel --json        # when P2P / direct connection fails
  & $client hosts --json
  & $client discover --json
  ```
- **Host machine** (safe: checks `PiuLinkRustStream`, displays, audio devices, tunnel/UDP, port block listeners, Companion `48011`, local `/serverinfo`, GPU, firewall, display recovery, and stream encoder logs):
  ```powershell
  & $hostCli summary --json      # one-shot Host summary: service, ports/48011, displays, latest stream & recovery state
  & $hostCli check --json        # full self-check: service, listeners, firewall, audio/mic, tunnel/UDP, GPU
  & $hostCli doctor --json       # deep Host diagnostics including display topology & recovery state
  & $hostCli displays --json     # display inventory + display-recovery.log (SESSION_RESP / CAPTURE_OK / RESIZE_VIDEO_OK)
  & $hostCli stream-log --json   # recent stream-host.log encoder/capture/audio lines (Video encoder selected / capture mode)
  & $hostCli status --json
  & $hostCli port --json
  Get-Service PiuLinkRustStream -ErrorAction SilentlyContinue
  ```
- **Targeted reachability & paired-host inspection** (replace `<host>` locally only for diagnosis; never echo private IPs/hostnames into uploaded reports):
  ```powershell
  & $client probe <host[:port]> --json
  & $client apps <host> --json
  & $client displays <host> --json
  & $hostCli probe <host[:port]>
  ```
- **Filter local logs for ERROR / WARN / failure signals** (keep output compact; do not dump full logs):
  ```powershell
  # Client: keep only error/warning or failure/crash/connect events from recent lines
  (& $client logs --lines 50 --json | ConvertFrom-Json) |
    Where-Object { $_.level -in @('error','warning','ERR','WARN') -or $_.code -match '(error|fail|crash|connect\.)' }

  # Host: filter recent log lines to ERROR / WARN / Fail / Exception only
  (& $hostCli logs --lines 50 --json | ConvertFrom-Json) |
    Select-String -Pattern '\b(ERROR|WARN|WARNING|FAIL|FAILED|EXCEPTION|CRASH)\b'
  ```

## Step 2 — Query Uploaded Diagnostic Receipts & Multi-Endpoint Correlation

When the user provides one or more **20-character lowercase hex `receipt` IDs** (from PC Host, Windows/macOS/Linux Client, Android, iOS, or HarmonyOS) and you have read access to the diagnostics service (`PIULINK_DIAGNOSTICS_READ_TOKEN`), fetch only the sanitized server-side records instead of asking for raw logs.

### Authenticated Read-Only Query API (`GET /piulink/v1/diagnostics`)

- **Authentication**: Send `Authorization: Bearer <PIULINK_DIAGNOSTICS_READ_TOKEN>` (read from environment variable; **never** hardcode or print the token). If the server has no read token configured, the endpoint is disabled and returns `404`.
- **Single receipt (ERROR/WARN priority)**:
  ```powershell
  # $base = e.g. $env:PIULINK_DIAGNOSTICS_URL (such as https://<diagnostics-host>/piulink/v1/diagnostics)
  $headers = @{ Authorization = "Bearer $env:PIULINK_DIAGNOSTICS_READ_TOKEN" }
  Invoke-RestMethod -Uri "$base/<receipt>?priority_only=1" -Headers $headers
  # Optional filters: min_level=debug|info|warning|error, priority_only=1 (ERROR/WARN/failure events only)
  ```
- **Multi-endpoint batch query (recommended for PC Host + Phone/Client correlation, up to 8 receipts)**:
  ```powershell
  Invoke-RestMethod -Uri "$base`?receipts=<host_receipt>,<client_receipt>&priority_only=1" -Headers $headers
  ```
- **Recent anonymized reports (when receipt ID is unavailable)**:
  ```powershell
  # Filter by platform, min_level, since (Unix seconds), limit (1..20)
  Invoke-RestMethod -Uri "$base`?platform=android&min_level=warning&since=<unix_sec>&limit=10" -Headers $headers
  ```
  Equivalent `curl` (macOS/Linux):
  ```bash
  curl -fsS -H "Authorization: Bearer $PIULINK_DIAGNOSTICS_READ_TOKEN" \
    "$PIULINK_DIAGNOSTICS_URL?receipts=<host_receipt>,<client_receipt>&priority_only=1"
  ```

### Response Schema

- **Single (`200 OK`)**:
  ```json
  {
    "receipt": "<20-char lowercase hex>",
    "receivedAt": "<RFC3339>",
    "schema": 1,
    "platform": "windows-host | windows-client | macos-client | macos-host | linux-host | linux-client | android | ios | harmony-client | web | piulink-support",
    "version": "X.Y.Z",
    "description": "<optional sanitized summary>",
    "summary": {
      "totalEvents": 12,
      "errorCount": 2,
      "warningCount": 3,
      "hasCrash": false,
      "hasConnectionFailure": true,
      "highestLevel": "error"
    },
    "events": [
      { "time": 1760000000, "code": "connect.failed", "level": "error", "reason": "timeout" }
    ]
  }
  ```
- **Batch / List (`200 OK`)**: `{ "reports": [ ...same as single... ], "missing": [ "<not-found-or-expired-receipt>" ] }`.
- Always check `summary` (`highestLevel`, `errorCount`, `warningCount`, `hasCrash`, `hasConnectionFailure`) first, then inspect the prioritized `events[]`. Only re-query without `priority_only=1` (or with `min_level=info`) if surrounding context is strictly needed.

### Multi-Endpoint Correlation Checklist

When troubleshooting connection, pairing, P2P/tunnel, or streaming failures:

1. **Request the missing side if needed**: If you only have PC Host logs (or only phone/client logs) and the root cause is not conclusive, explicitly ask the user to click **「上传诊断日志」** on the other device and share its 20-character `receipt` ID.
2. **Align timelines**: Compare `receivedAt` and `events[].time` (Unix seconds) across both reports to confirm they cover the same failure window.
3. **Cross-check cause vs. symptom**:
   - **Resolution / HUD mismatch**: compare `piulink-host displays --json` (`display-recovery.log` entries `SESSION_RESP`, `CAPTURE_OK`, `RESIZE_VIDEO_OK`) against `piulink-host stream-log --json` (`Video encoder selected: WxH@fps` / `Video capture mode updated`) and `piulink hud-log --json` (client decoded `width x height`, `codec`, `rendered_fps`). This pinpoints whether the mismatch happened at virtual display mode setup, host capture/encoder selection, or client decode/render.
   - **Privacy screen / super-screen / display switch**: correlate `piulink-host displays --json` (`display-recovery.log` `CAPTURE_OK` encoded mode and topology state) with client `piulink hud-log --json` and `piulink trace on --json` when reproducing a hot switch or privacy-screen toggle; use `piulink-host repair-desktop` to restore desktop topology cleanly.
   - **Virtual microphone / USBIP / audio capture**: check `piulink-host check --json` (audio output and virtual microphone readiness) alongside `piulink-host stream-log --json` (`stream-host.log` audio lines). For macOS, Android, and iOS clients, verify OS microphone permission is granted and the host virtual mic device is enabled and selected as the input device in the target app.
   - **Companion 48011 dual-stack / firewall / custom port**: compare `piulink-host summary --json` and `piulink-host port --json` (confirming base port and Companion `48011` IPv4/IPv6 dual-stack listeners and firewall rules) against `piulink probe <host> --json` and `piulink doctor --json` (`customPort`).
   - Client shows `connect.*` with `reason: timeout|refused|offline` + Host has `Listeners` not listening or firewall blocked → Host port/firewall/service issue.
   - Client shows `connect.*` with `reason: tls|rejected` + Host shows healthy listeners → pairing certificate mismatch/revocation; re-pair in PiuLink UI.
   - Both sides show P2P/ICE/STUN errors → NAT/UDP restriction; check `piulink tunnel --json` and Host `check --json`.
   - Host shows encoder/display errors while Client shows black screen or decoder stall → Host GPU/virtual display topology issue (`piulink-host doctor` / `repair-desktop`).
4. **Check version skew**: Compare `platform` and `version` across both reports to catch protocol or compatibility mismatches.

## Step 3 — Decision Tree for Root Cause

| Symptom / Field | Likely Cause | Recommended Action |
| --- | --- | --- |
| `Services.PiuLinkRustStream != "Running"` or `Get-Service PiuLinkRustStream` stopped | Pure-Rust streaming service stopped or blocked | Run `Start-Service PiuLinkRustStream` (elevated PowerShell) |
| `Listeners["TCP/<base>(HTTP)"] == "NotListening"` or `LoopbackOnly` | Port conflict or binding failure on default `48989` (or custom port) | Run `piulink-host port` to check derived ports; change base port via `piulink-host set-port <port>` and restart service via elevated `Restart-Service PiuLinkRustStream` |
| `LocalServerInfo != "Ready"` | AV/firewall blocking `piulink-stream-host.exe` or service starting up | Inspect Host firewall rules and check `Suggestions` array in `piulink-host check --json` |
| `CredentialReady == false` | Secure Host control credential missing for current Windows user | Launch `PiuLink Host` UI once under that Windows user account |
| `piulink probe <host>` returns exit `2` (`isReachable: false`) or Companion `48011` fails | Wrong base port (`48989` vs custom), dual-stack IPv4/IPv6 bind or firewall blocking `48011`/base port, or LAN/Tailscale unreachable | Compare `piulink-host summary --json` and `piulink-host port --json` on Host against `piulink probe <host> --json` and `piulink doctor --json` (`customPort`) on Client; verify firewall rules for both base port and Companion `48011` |
| Recent `connect.*` event `reason` (`tls`, `rejected`, `timeout`, `refused`, `offline`) | `tls`/`rejected`: unverified or revoked pairing -> re-pair in PiuLink UI. `timeout`/`refused`/`offline`: host asleep, wrong port, or firewall | Guide user through exact corrective step; cross-check Host receipt if unclear |
| Stuck active stream on Host | Previous session did not tear down cleanly | Run `piulink-host end-stream` |
| Resolution or HUD size mismatch (blurry / wrong aspect / wrong `WxH`) | Virtual display mode, Host capture/encoder mode, and Client decoded frame diverged | Correlate `piulink-host displays --json` (`display-recovery.log`: `SESSION_RESP`, `CAPTURE_OK`, `RESIZE_VIDEO_OK`), `piulink-host stream-log --json` (`Video encoder selected: WxH@fps`, `Video capture mode updated`), and `piulink hud-log --json` (client `width x height`) |
| Black screen / privacy screen / super-screen / display switch glitch | Display topology or encoded capture mode did not transition or restore cleanly | Inspect `piulink-host displays --json` (`display-recovery.log` and `CAPTURE_OK` encoded mode), run `piulink-host doctor --json`, then restore topology via `piulink-host repair-desktop` |
| Virtual microphone / USBIP / no audio / audio capture missing | Audio output device, virtual mic driver/USBIP pipeline, or client OS mic permission not ready | Run `piulink-host check --json` and inspect `piulink-host stream-log --json` (`stream-host.log` audio lines); verify virtual mic is enabled on Host and mic permission is granted on macOS/Android/iOS Client |
| P2P / direct tunnel connection fails | UDP socket bind blocked or STUN/ICE unreachable | Run `piulink tunnel --json` on the client and `piulink-host check --json` on the host (or compare both receipts) |
| Stuttering / frame drops / encode-decode errors | Hardware encoder/decoder fallback or bitrate/RTT spike | Run `piulink doctor --json`, `piulink hud-log --lines 20 --json`, and `piulink stream-stats --json` on Client (enable `piulink trace on --json` to reproduce, then `piulink trace off --json`), and correlate with `piulink-host stream-log --json` and `piulink-host summary --json` on Host |
| Diagnostic log upload fails with `HTTP 400` (`invalid_payload: ...`) | Payload violates `POST /piulink/v1/diagnostics` schema: unknown top-level field, unsupported `platform` (e.g. older HarmonyOS/client build), non-whitelisted `events[].code`, `reason`/`symbol` on disallowed event codes in older builds, `description > 500` runes, or UTF-8 body `> 32768` bytes (`> 16384` bytes on legacy collectors) | Run `upload-logs --dry-run --json` to inspect the exact payload and read the server's `invalid_payload: ...` detail; ensure no unknown top-level fields, keep `description` concise (`<= 500` chars), and update older clients/collectors to a fixed release |

## Step 4 — Privacy-First Two-Phase Upload Protocol

CLI diagnostic log upload (`upload-logs` / `diagnose --upload`) is provided by the Client CLI (`piulink.exe`). For the Host machine (or mobile platforms), guide the user to click **「上传诊断日志」** in the PiuLink Host/App UI and share the resulting 20-character `receipt` ID.

Always follow the transparent two-phase stateless protocol for Client CLI uploads:

1. **Dry-Run Preview (100% Stateless, Zero Network Traffic)**:
   ```powershell
   & $client upload-logs --dry-run --json --description "<brief symptom without personal data>"
   ```
   Also supported combined with `diagnose`:
   ```powershell
   & $client diagnose --json --upload --dry-run --description "<brief symptom without personal data>"
   ```
2. **Verify Schema & Privacy, Then Present to User**:
   - Inspect the returned JSON `payload` against the `POST /piulink/v1/diagnostics` contract:
     - `Content-Type: application/json`, UTF-8 body `<= 32768` bytes (`<= 16384` bytes for legacy collectors).
     - Allowed top-level fields only: `schema` (`1`), `platform` (`windows-host`, `windows-client`, `macos-client`, `macos-host`, `linux-host`, `linux-client`, `android`, `ios`, `harmony-client`, `web`, `piulink-support`), `version` (`X.Y.Z`), optional `description` (`<= 500` runes, no control chars), and `events` (`1..96` items, prioritizing `error`/`warning`/failure events when capped).
     - Allowed event fields: `time` (Unix seconds), `code` (allowlisted event code), `level` (`debug|info|warning|error`), plus optional allowlisted metadata (`reason`, `symbol`, `value`, `port`, `status`, `elapsedMs`, `build`).
   - Confirm no personal IPs, usernames, hostnames, keys, or invite links remain (strings matching those are automatically scrubbed to `[ip]`, `[path]`, `[url]`, `[redacted]`).
   - Show the user the exact `payload` summary (highlighting ERROR/WARN counts and key event codes rather than dumping raw noise) and explicitly ask whether they approve uploading.
3. **Upload After Explicit User Approval**:
   - Wait for explicit user confirmation in chat, then run with `--yes`:
     ```powershell
     & $client upload-logs --yes --json --description "<same brief symptom>"
     ```
   - Report the returned 20-character `receipt` ID to the user. If diagnosing a two-sided connection/streaming issue, remind them they can also upload logs from the other device so both `receipt` IDs can be correlated together.
