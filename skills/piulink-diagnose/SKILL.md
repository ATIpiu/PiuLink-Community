---
name: piulink-diagnose
description: Stateless CLI diagnostic playbook for external AI agents (Claude Code, Codex, Antigravity, local LLMs) to troubleshoot PiuLink client and host connection, streaming, pairing, and display issues, prioritize ERROR/WARN log signals without dumping raw logs, query uploaded anonymized diagnostic receipts for multi-endpoint correlation, and safely upload anonymized app-only logs only after explicit user consent.
---

# PiuLink Stateless AI Diagnostic Playbook

> **给用户的说明（中文）**：遇到连接、黑屏、锁屏、卡顿、服务异常或端口问题时，可以让 AI 使用本 Skill 进行无状态一键排查与修复。本 Skill 遵循**只看关键报错（ERROR/WARN）不贴整份全量日志**原则，支持结合**电脑端 + 手机端/另一端**的脱敏回执编号进行多端联合排查，并内置**自动上传脱敏诊断日志**功能——在执行实际上传前，AI **必须先通过 `--dry-run` 展示即将发送的完整内容并征求你的明确同意，由你检查确认不包含任何个人隐私信息后才会提交**。

Use this skill whenever the user asks you to diagnose a PiuLink streaming, connection, pairing, custom-port, service, or display issue, inspect uploaded diagnostic receipts, or submit anonymized diagnostic logs.

## Quick Install / Self-Bootstrap from CLI

Both `piulink.exe` (Client) and `piulink-host.exe` (Host) embed this exact `SKILL.md`. You can inspect or install it into common AI agent skill directories directly from either CLI:

```powershell
# Print the embedded SKILL.md
& $client skill show
& $hostCli skill show

# Check installation status across Claude Code, Codex, Cursor, and universal (~/.agents)
& $client skill status --json
& $hostCli skill status --json

# Install for all supported agents (or pass --agent claude|codex|cursor|agents, or --path <dir>)
& $client skill install --json
& $hostCli skill install --json
```

## Core Design Principles

1. **Stateless Single-Shot CLI**: Every `piulink` and `piulink-host` diagnostic command runs once, mutates no persistent state, holds no background daemon session, and returns structured JSON (`--json`) with deterministic exit codes:
   - `0`: Healthy / ready / dry-run succeeded
   - `1`: Operation or execution failure
   - `2`: Service/network self-check failed (`check`, `doctor`, `probe`), or upload paused pending explicit user confirmation
   - `64`: Invalid arguments
2. **ERROR/WARN First — Never Dump Full Raw Logs**:
   - **NEVER** ask the user to copy-paste an entire raw log file, and **NEVER** paste unfiltered full logs into reports or chat replies.
   - Always inspect structured state fields first (`status`, `check`, `doctor`, `tunnel`, `stream-stats`) and filter local or uploaded logs to **ERROR / WARN / failure events** (`error`, `warning`, `*_failed`, `connect.*`, `crash.*`) plus key environment/state fields.
   - If the user is on a mobile/secondary device or non-CLI platform, ask them to click **「上传诊断日志」 (Upload Diagnostic Logs)** in PiuLink settings and share only the **20-character `receipt` ID** instead of copying raw logs.
3. **Multi-Endpoint Cross-Check (多端联合诊断)**:
   - Streaming, pairing, P2P/tunnel, black-screen, and stutter issues often cannot be diagnosed from one machine alone (e.g., PC Host logs look normal while the mobile Client hits a TLS/NAT/timeout failure, or vice versa).
   - Whenever possible, correlate **both ends** (e.g., PC Host + Android/iOS/HarmonyOS/macOS/Windows Client) using local CLI probes and/or their uploaded 20-character `receipt` IDs.
4. **Privacy First (Zero Secrets / Zero PII)**:
   - NEVER pass saved hostnames, personal IP addresses, usernames, passwords, PINs, pairing keys, bearer tokens, or invite links into shared reports or unredacted upload descriptions.
   - All `logs`, `diagnose`, and `upload-logs` payloads are strictly app-only metadata (`schema`, `platform`, `version`, coarse `[env: OS | Cores | Display/GPU]`, and allowlisted/scrubbed event codes).

## Locate Binaries

On Windows (installed suite):

```powershell
$client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
```

When running directly from a source checkout:

```powershell
# Host CLI
dotnet run --project apps/windows-host/src/PiuLink.Host.Cli -c Release -- check --json
# Client CLI
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- diagnose --json
```

## Step 1 — Run Targeted Read-Only Stateless Probes (ERROR/WARN First)

Run only the probes relevant to the reported symptom first, without modifying configuration:

- **Client machine** (safe: returns version, coarse env, saved host count, and recent anonymized events — never hostnames or IPs):
  ```powershell
  & $client status --json
  & $client diagnose --json
  & $client tunnel --json        # when P2P / direct connection fails
  & $client stream-stats --json  # when stuttering / frame drops / decode errors occur
  & $client hosts --json
  & $client discover --json
  ```
- **Host machine** (safe: checks `PiuLinkRustStream`, displays, audio devices, tunnel/UDP, port block listeners, local `/serverinfo`, GPU, firewall, and recent events):
  ```powershell
  & $hostCli check --json
  & $hostCli doctor --json
  & $hostCli status --json
  & $hostCli service status --json
  & $hostCli port
  & $hostCli displays --json     # when black screen / virtual display issue occurs
  & $hostCli audio --json        # when audio / virtual sound device issue occurs
  & $hostCli tunnel --json       # when P2P / STUN / ICE issue occurs
  & $hostCli stream-stats --json # when stuttering / encode errors occur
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
   - Client shows `connect.*` with `reason: timeout|refused|offline` + Host has `Listeners` not listening or firewall blocked → Host port/firewall/service issue.
   - Client shows `connect.*` with `reason: tls|rejected` + Host shows healthy listeners → pairing certificate mismatch/revocation; re-pair in PiuLink UI.
   - Both sides show P2P/ICE/STUN errors → NAT/UDP restriction; check `tunnel --json` on both sides.
   - Host shows encoder/display errors while Client shows black screen or decoder stall → Host GPU/virtual display topology issue (`displays --json` / `repair-desktop`).
4. **Check version skew**: Compare `platform` and `version` across both reports to catch protocol or compatibility mismatches.

## Step 3 — Decision Tree for Root Cause

| Symptom / Field | Likely Cause | Recommended Action |
| --- | --- | --- |
| `Services.PiuLinkRustStream != "Running"` or `service status` stopped | Pure-Rust streaming service stopped or blocked | Run `piulink-host service start --json` (elevated) or `Start-Service PiuLinkRustStream` |
| `Listeners["TCP/<base>(HTTP)"] == "NotListening"` or `LoopbackOnly` | Port conflict or binding failure on default `48989` (or custom port) | Run `piulink-host port` to check derived ports; change base port via `piulink-host set-port <port>` + `piulink-host service restart --json` |
| `LocalServerInfo != "Ready"` | AV/firewall blocking `piulink-stream-host.exe` or service starting up | Inspect Host firewall rules and check `Suggestions` array in `piulink-host check --json` |
| `CredentialReady == false` | Secure Host control credential missing for current Windows user | Launch `PiuLink Host` UI once under that Windows user account |
| `piulink probe <host>` returns exit `2` (`isReachable: false`) | Wrong base port (`48989` vs custom), LAN/Tailscale unreachable, or Host firewall blocking incoming TCP | Compare `piulink-host port` on Host vs Client custom port setting |
| Recent `connect.*` event `reason` (`tls`, `rejected`, `timeout`, `refused`, `offline`) | `tls`/`rejected`: unverified or revoked pairing -> re-pair in PiuLink UI. `timeout`/`refused`/`offline`: host asleep, wrong port, or firewall | Guide user through exact corrective step; cross-check Host receipt if unclear |
| Stuck active stream on Host | Previous session did not tear down cleanly | Run `piulink-host end-stream` |
| Black screen / stuck virtual display after disconnect | Display topology not restored cleanly | Inspect `piulink-host displays --json` then run `piulink-host repair-desktop` |
| No audio / virtual sound device missing | Audio output or virtual audio device not ready | Run `piulink-host audio --json` to inspect active sound devices |
| P2P / direct tunnel connection fails | UDP socket bind blocked or STUN/ICE unreachable | Run `piulink tunnel --json` and `piulink-host tunnel --json` (or compare both receipts) |
| Stuttering / frame drops / encode-decode errors | Hardware encoder/decoder fallback or bitrate/RTT spike | Run `piulink stream-stats --json` and `piulink-host stream-stats --json` |
| Diagnostic log upload fails with `HTTP 400` (`invalid_payload: ...`) | Payload violates `POST /piulink/v1/diagnostics` schema: unknown top-level field, unsupported `platform` (e.g. older HarmonyOS/client build), non-whitelisted `events[].code`, `reason`/`symbol` on disallowed event codes in older builds, `description > 500` runes, or UTF-8 body `> 32768` bytes (`> 16384` bytes on legacy collectors) | Run `upload-logs --dry-run --json` to inspect the exact payload and read the server's `invalid_payload: ...` detail; ensure no unknown top-level fields, keep `description` concise (`<= 500` chars), and update older clients/collectors to a fixed release |

## Step 4 — Mandatory Privacy-First Upload Protocol

Never trigger an upload silently. Always use the two-phase stateless protocol:

1. **Dry-Run Preview (100% Stateless, Zero Network Traffic)**:
   ```powershell
   & $client upload-logs --dry-run --json --description "<brief symptom without personal data>"
   # or for Host:
   & $hostCli upload-logs --dry-run --json --description "<brief symptom without personal data>"
   ```
   Also supported combined with self-check:
   ```powershell
   & $hostCli check --json --upload --dry-run
   ```
2. **Verify Schema & Privacy, Then Present to User**:
   - Inspect the returned JSON `payload` against the `POST /piulink/v1/diagnostics` contract:
     - `Content-Type: application/json`, UTF-8 body `<= 32768` bytes (`<= 16384` bytes for legacy collectors).
     - Allowed top-level fields only: `schema` (`1`), `platform` (`windows-host`, `windows-client`, `macos-client`, `macos-host`, `linux-host`, `linux-client`, `android`, `ios`, `harmony-client`, `web`, `piulink-support`), `version` (`X.Y.Z`), optional `description` (`<= 500` runes, no control chars), and `events` (`1..96` items, prioritizing `error`/`warning`/failure events when capped).
     - Allowed event fields: `time` (Unix seconds), `code` (allowlisted event code), `level` (`debug|info|warning|error`), plus optional allowlisted metadata (`reason`, `symbol`, `value`, `port`, `status`, `elapsedMs`, `build`).
   - Confirm no personal IPs, usernames, hostnames, keys, or invite links remain (strings matching those are automatically scrubbed to `[ip]`, `[path]`, `[url]`, `[redacted]`).
   - Show the user the exact `payload` summary (highlighting ERROR/WARN counts and key event codes rather than dumping raw noise) and explicitly ask whether they approve uploading.
3. **Upload Only After Explicit User Approval**:
   - Do **not** pass `--yes` until the user explicitly confirms in chat.
   - Once approved, execute:
     ```powershell
     & $client upload-logs --yes --json --description "<same brief symptom>"
     # or for Host:
     & $hostCli upload-logs --yes --json --description "<same brief symptom>"
     ```
   - Report the returned 20-character `receipt` ID to the user. If diagnosing a two-sided connection/streaming issue, remind them they can also upload logs from the other device so both `receipt` IDs can be correlated together.
