---
name: piulink-diagnose
description: Stateless CLI diagnostic playbook for external AI agents (Claude Code, Codex, Antigravity, local LLMs) to troubleshoot PiuLink client and host connection, streaming, pairing, and display issues, inspect anonymized logs, and safely upload anonymized app-only logs only after explicit user consent.
---

# PiuLink Stateless AI Diagnostic Playbook

> **给用户的说明（中文）**：遇到连接、黑屏、锁屏、服务异常或端口问题时，可以让 AI 使用本 Skill 进行无状态一键排查与修复。本 Skill 还内置了**自动上传脱敏诊断日志**功能——在执行实际上传前，AI **必须先通过 `--dry-run` 展示即将发送的完整内容并征求你的明确同意，由你检查确认不包含任何个人隐私信息后才会提交**。

Use this skill whenever the user asks you to diagnose a PiuLink streaming, connection, pairing, custom-port, service, or display issue, or when an exception needs anonymized diagnostic log submission.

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
2. **Privacy First (Zero Secrets / Zero PII)**:
   - NEVER pass saved hostnames, personal IP addresses, usernames, passwords, PINs, pairing keys, or invite links into shared reports or unredacted upload descriptions.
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

## Step 1 — Run Read-Only Stateless Probes

Collect app-only telemetry first without modifying configuration or prompting the user yet:

- **Client machine** (safe: returns version, coarse env, saved host count, and recent anonymized events — never hostnames or IPs):
  ```powershell
  & $client status --json
  & $client tunnel --json
  & $client stream-stats --json
  & $client diagnose --json
  & $client logs --lines 30 --json
  & $client hosts --json
  & $client discover --json
  ```
- **Host machine** (safe: checks `PiuLinkRustStream`, displays, audio devices, tunnel/UDP, port block listeners, local `/serverinfo`, GPU, firewall, and recent events):
  ```powershell
  & $hostCli status --json
  & $hostCli displays --json
  & $hostCli audio --json
  & $hostCli tunnel --json
  & $hostCli stream-stats --json
  & $hostCli check --json
  & $hostCli doctor --json
  & $hostCli logs --lines 30 --json
  & $hostCli service status --json
  & $hostCli port
  ```
- **Targeted reachability & paired-host inspection** (replace `<host>` with the target only locally for diagnosis):
  ```powershell
  & $client probe <host[:port]> --json
  & $client apps <host> --json
  & $client displays <host> --json
  & $hostCli probe <host[:port]>
  ```

## Step 2 — Decision Tree for Root Cause

| Symptom / Field | Likely Cause | Recommended Action |
| --- | --- | --- |
| `Services.PiuLinkRustStream != "Running"` or `service status` stopped | Pure-Rust streaming service stopped or blocked | Run `piulink-host service start --json` (elevated) or `Start-Service PiuLinkRustStream` |
| `Listeners["TCP/<base>(HTTP)"] == "NotListening"` or `LoopbackOnly` | Port conflict or binding failure on default `48989` (or custom port) | Run `piulink-host port` to check derived ports; change base port via `piulink-host set-port <port>` + `piulink-host service restart --json` |
| `LocalServerInfo != "Ready"` | AV/firewall blocking `piulink-stream-host.exe` or service starting up | Inspect Host firewall rules and check `Suggestions` array in `piulink-host check --json` |
| `CredentialReady == false` | Secure Host control credential missing for current Windows user | Launch `PiuLink Host` UI once under that Windows user account |
| `piulink probe <host>` returns exit `2` (`isReachable: false`) | Wrong base port (`48989` vs custom), LAN/Tailscale unreachable, or Host firewall blocking incoming TCP | Compare `piulink-host port` on Host vs Client custom port setting |
| Recent `connect.*` event `reason` (`tls`, `rejected`, `timeout`, `refused`, `offline`) | `tls`/`rejected`: unverified or revoked pairing -> re-pair in PiuLink UI. `timeout`/`refused`/`offline`: host asleep, wrong port, or firewall | Guide user through exact corrective step |
| Stuck active stream on Host | Previous session did not tear down cleanly | Run `piulink-host end-stream` |
| Black screen / stuck virtual display after disconnect | Display topology not restored cleanly | Inspect `piulink-host displays --json` then run `piulink-host repair-desktop` |
| No audio / virtual sound device missing | Audio output or virtual audio device not ready | Run `piulink-host audio --json` to inspect active sound devices |
| P2P / direct tunnel connection fails | UDP socket bind blocked or STUN/ICE unreachable | Run `piulink tunnel --json` and `piulink-host tunnel --json` |
| Stuttering / frame drops / encode-decode errors | Hardware encoder/decoder fallback or bitrate/RTT spike | Run `piulink stream-stats --json` and `piulink-host stream-stats --json` |

## Step 3 — Mandatory Privacy-First Upload Protocol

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
2. **Verify & Present to User**:
   - Inspect the returned JSON `payload` (`schema`, `platform`, `version`, `description`, `events`).
   - Confirm no personal IPs, usernames, hostnames, keys, or invite links remain (strings matching those are automatically scrubbed to `[ip]`, `[path]`, `[url]`, `[redacted]`).
   - Show the user the exact `payload` summary and explicitly ask whether they approve uploading.
3. **Upload Only After Explicit User Approval**:
   - Do **not** pass `--yes` until the user explicitly confirms in chat.
   - Once approved, execute:
     ```powershell
     & $client upload-logs --yes --json --description "<same brief symptom>"
     # or for Host:
     & $hostCli upload-logs --yes --json --description "<same brief symptom>"
     ```
   - Report the returned 20-character `receipt` ID to the user.
