---
name: piulink-diagnose
description: Stateless cross-platform CLI & MCP diagnostic playbook for AI agents (Claude Code, Codex, Cursor, Gemini CLI, Antigravity) to troubleshoot PiuLink connection, streaming, HUD latency, UDP QoS, virtual display, lock-screen, and pairing issues, correlate 20-char receipts, and upload sanitized logs with two-phase user consent.
---

# PiuLink Modular AI Diagnostic Playbook

> **给用户的说明（中文）**：遇到连接失败、黑屏、锁屏、卡顿掉帧、虚拟屏残留或 P2P 打洞问题时，可让 AI 调用本 Skill 执行无状态排查。AI 默认**优先提取结构化健康结论与 ERROR/WARN 关键信号**（避免刷屏式粘贴全量日志），支持结合**控制端 + 被控端** 20 位脱敏回执联合定位；如需上传诊断日志，AI 会**先通过 `--dry-run` 展示完整脱敏负载并征得你的明确同意后，才带 `--yes` 提交**。

Use this skill whenever diagnosing PiuLink connection, pairing, P2P/UDP QoS, display topology, lock-screen, service, audio/microphone, or streaming performance issues across Windows, macOS, Linux, Android, iOS, and HarmonyOS.

## 1. Fast Path: One-Shot Bundle, Built-In MCP & Skill Bootstrap

1. **Single-Command Local Alignment (Recommended First Step on Windows)**:
   Run `bundle` first to capture sanitized Client `doctor + hud-log + trace-log` alongside co-located Host `summary` in one stateless JSON call — no `PIULINK_DIAGNOSTICS_READ_TOKEN` required:
   ```powershell
   $client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
   $hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
   & $client bundle --with-local-host --json
   ```
2. **Zero-Dependency Built-In MCP Servers**:
   Connect Claude Code, Codex, Cursor, or Gemini CLI directly over `stdio` without external runtimes:
   ```json
   {
     "mcpServers": {
       "piulink-client": { "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Client\\piulink.exe", "args": ["mcp"] },
       "piulink-host":   { "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Host\\piulink-host.exe", "args": ["mcp"] }
     }
   }
   ```
3. **Self-Bootstrap Skill Installation & Portable Export**:
   ```powershell
   # Windows CLI: status / show / install into claude | codex | cursor | gemini | agents | all (or --path <dir>)
   & $client skill status --json
   & $client skill install --agent all --json
   ```
   ```bash
   # macOS CLI: inspect status or install embedded skill
   /Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli skill install --agent all --json
   ```
   Both Windows and macOS settings UIs also export a portable `piulink-diagnose-skill.zip` archive.

## 2. Health Verdicts, Exit Codes & Quantitative Thresholds

### Structured Verdict (`doctor` / `check` / `summary`)

- Inspect `overallStatus` (`healthy` | `degraded` | `unhealthy`) and iterate `findings[]` (`code`, `severity`, `summary`, `suggestedCommand`) before scanning raw log lines.
- Pass `--strict-exit` in automated scripts or CI health gates to map health directly to exit codes:
  - `0`: `healthy` (or standard command success without `--strict-exit`)
  - `4`: `degraded` (service reachable with warnings, e.g., virtual display fallback or third-party firewall notice)
  - `3`: `unhealthy` (blocking service, port listener, or desktop capture failure)
  - Standard CLI codes: `1` execution failure, `2` probe unreachable / UDP bind failed / upload awaiting `--yes`, `64` invalid arguments, `130` user cancelled.

### Quantitative Streaming & Network Thresholds

| Metric (Source) | Healthy Baseline | Bottleneck Signal | Recommended Action |
| --- | --- | --- | --- |
| `host_encode_ms` (`piulink hud-log --json`) | `<= 8 ms` @ 60fps (`<= 4 ms` @ 120fps) | Sustained above target frame budget | GPU encoder overloaded or software fallback; inspect `piulink-host stream-log --json` (`Video encoder selected`) and switch to NVENC/AMF/QSV or lower resolution. |
| `avg_decode_ms` (`piulink hud-log --json`) | `<= 6 ms` | Sustained `> 10 ms` | Client decoder bottleneck; switch to hardware-friendly codec via `piulink prefs set <host> --codec h264 --json` or disable HDR / 4:4:4. |
| `queue_render_ms` (`piulink hud-log --json`) | `<= 8 ms` | Sustained `> 12 ms` | Frame pacing / VSync / compositor refresh mismatch; align client display refresh rate and toggle VSync or frame pacing mode. |
| UDP QoS (`piulink qos-probe [host[:port]] --json`) | `totalLossPct < 3%`, `jitterMs < 20 ms` | `burst.lossPct >= 15%`, `totalLossPct >= 10%`, or `jitterMs >= 45 ms` (`policedSuspected: true`) | ISP/router UDP rate-limiting; prefer HEVC (`--codec hevc`), reduce target bitrate, or pick the best route via `piulink routes <host> --probe-all --json`. |

## 3. Targeted Read-Only Stateless Probes

Run focused `--json` commands matching the reported symptom (keep personal hostnames and `<lan-ip>` values local):

```powershell
# Client: health, per-route reachability, invite validation, HUD & per-second trace, UDP QoS
& $client doctor --json
& $client hud-log --lines 20 --json
& $client trace status --json          # toggle reproduction capture with: trace on --json -> trace-log --lines 30 --json -> trace off --json
& $client qos-probe --json
& $client routes <host> --probe-all --json
& $client parse-invite "<invite-link>" --json
& $client probe <host[:port]> --json

# Host: one-shot summary, full check, displays & recovery journal, encoder log, virtual devices, targeted logs
& $hostCli summary --strict-exit --json
& $hostCli check --json
& $hostCli displays --lines 30 --json
& $hostCli stream-log --lines 40 --json
& $hostCli vdev status --json          # also: create-vdd | disable-vdd | install-vdd | install-mic
& $hostCli service status --json       # also: start | stop | restart | refresh
& $hostCli lease status --json         # also: reset (clears stale 6h exclusive display lease)
& $hostCli devices list --json         # also: approvals list --json | invite status --json | prefs show --json
& $hostCli logs --source all --level warn --lines 40 --json  # sources: all|stream|host|prelogin|crash|recovery
```

Cross-platform CLI & source-checkout equivalents (for standalone embedded usage):

```bash
# macOS unified CLI (check TCC Screen Recording & Accessibility, App Translocation, BlackHole 2ch, ports, logs)
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli doctor --strict-exit --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli logs --lines 40 --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli port --json

# Linux Integrated Suite CLI (X11/XWayland, /dev/dri/renderD128 VA-API/NVENC, $XDG_STATE_HOME/piulink/host.log)
piulink-linux-client --json diagnose
piulink-linux-client --json probe <host> --port 48011
piulink-linux-client --json displays <host> --port 48011
piulink-linux-client --json parse-invite "<invite-url>"
piulink-linux-client --json p2p-stream "<invite-url>" --headless-frames 30 --password-stdin

# Windows pure-Rust source checkout
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- bundle --with-local-host --json
cargo run --manifest-path apps/windows-host/rust-host/Cargo.toml --release --bin piulink-host -- summary --json
```

## 4. Deep-Water Fault Decision Matrix

| Symptom / Diagnostic Signal | Root Cause | Standard Resolution Path |
| --- | --- | --- |
| `FIREWALL_THIRD_PARTY_CONTROLLED` / `FIREWALL_MISSING_48011` / `probe` exit `2` | Third-party security suite (Huorong / 360 / Defender) managing firewall rules or blocking dual-stack ports | Allow `piulink-stream-host.exe`, base port (`48989` TCP + derived HTTP/HTTPS/RTSP/UDP), and Companion `48011`/`48012` (IPv4 + IPv6) in the security suite; verify with `piulink-host port --json` and `piulink-host check --json`. |
| `DISPLAY_NOT_READY`, headless black screen, or hot resolution switch disconnect | Missing MttVDD virtual display or mode-switch divergence across VDD, encoder, and decoder | Check `piulink-host vdev status --json` and create/enable virtual screen via `piulink-host vdev create-vdd --json`; compare `piulink-host displays --json` (`SESSION_RESP` / `CAPTURE_OK` / `RESIZE_VIDEO_OK`), `stream-log --json`, and `piulink hud-log --json`. |
| Physical monitor stays off or locked to virtual topology after unexpected disconnect | Active 6-hour exclusive display lease retained across abrupt network drop | Check lease state and release cleanly via `piulink-host lease reset --json`, then run `piulink-host repair-desktop --json` to restore physical display topology. |
| App windows invisible on physical monitor after ending Super Screen / virtual display | Windows remained positioned on detached virtual secondary coordinates | Gather stranded windows back to the active primary screen via `piulink-host recover-windows --json`. |
| Black screen at Windows lock screen, UAC prompt, or pre-login desktop | Session 0 / Winlogon pre-login helper warning, UIPI elevation boundary, or crash during desktop switch | Inspect `piulink-host logs --source prelogin --level warn --json` and `piulink-host logs --source crash --json`; confirm `PiuLinkRustStream` runs as service (`piulink-host service status --json`) and `48011` auto-unlock is ready. |
| P2P invite fails, `tunnel` / `qos-probe` fails, or Companion `48011` handshake times out | Expired invite (2-min TTL), clock skew, virtual NIC route preemption, dual-stack `48011` block, or symmetric NAT | Validate link via `piulink parse-invite "<invite>" --json`, run `piulink tunnel --json` and `piulink qos-probe --json`, test all endpoints via `piulink routes <host> --probe-all --json`, and ensure Host base port is `48989` for external P2P. |
| Android/Client reports `"无法访问邀请服务，请检查网络后重试"` while invite servers are reachable | P2P tunnel succeeded, then Companion TCP `48011` timed out (mapped to generic `IOException` on client), often because `PiuLink.Host.exe` is missing or `48011` is not listening | Inspect client log for `v1/resolve` + `v2/open` + `Host UUID verified` to confirm invite/P2P succeeded; verify `PiuLink.Host.exe` presence and `48011`/`48012` listeners on the Host (`piulink-host status --json`). |
| Connected with working input, but video freezes after first frame, drops to `0 FPS` on fast motion, or disconnects with `-101` every ~15 s | Residential ISP UDP token-bucket / QoS policer (e.g. ~1 MB burst bucket + ~1–1.5 Mbps sustained UDP cap) causing IDR recovery deadlock or idle bitrate inflation before fast motion | Compare `target_bitrate_mbps` vs received `bitrate_mbps` in `stream.hud.detailed_stats`, run `piulink qos-probe --json`, and check `stream-host.log` for `WAN IDR recovery relief` / `storm_count`. Ensure Host and Client run builds with WebRTC DTLS+SRTP framing, WAN IDR relief (active-motion gated with QoS ceiling hold), NVENC low-bitrate `enableMaxQP` relaxation, and the 24-frame client recovery reassembly window. |
| Windows upgrade (`0.2.x` → `0.7.x`) runs `PiuLinkRustStream` but `PiuLink.Host.exe` / `piulink-host.exe` is missing | MSI cross-generation upgrade file-versioning edge case (legacy versioned C# binaries vs pure-Rust binaries) or AV quarantine | Compare `manifest.json` against `C:\Program Files\ATIPiu Labs\PiuLink Host\`, inspect Defender/AV history, and restore all Host files cleanly via `PiuLink-Windows-<ver>-win-x64.exe /repair /log <path>`. |
| `connect.*` with `reason: tls` or `rejected` while Host listeners are healthy | Pairing certificate mismatch or revoked device trust after Host reinstall | Clear old pairing authorization in Client UI (or check `piulink-host devices list --json` / `approvals list --json`) and re-authorize with current Host access password. |
| Stuck active session or custom port mismatch | Previous session did not tear down or base port differs from `48989` | Run `piulink-host end-stream --json`; compare `piulink-host port --json` (`set-port <1024-65514\|default>`) with `piulink doctor --json` (`customPort`). |
| macOS Host cannot capture screen, inject input, or receive remote mic | TCC permissions stale after unsigned `.zip` update, App Translocation active, or BlackHole missing | Move bundle to `/Applications/PiuLink.app` (`xattr -l`), re-toggle `PiuLink` in **Privacy & Security → Screen Recording & Accessibility**, and install **BlackHole 2ch** for mic loopback. |
| Remote microphone silent or no host audio | Virtual mic driver not installed/selected, OS mic permission missing, or app muted | Run `piulink-host vdev status --json` (`install-mic` if needed) and `piulink-host stream-log --json`; verify OS microphone permission on macOS/Android/iOS Client. |

## 5. Two-Phase Privacy-Confirmed Upload & Multi-Endpoint Receipt Correlation

Follow the two-stage preview-then-confirm workflow for every CLI diagnostic upload:

1. **Stage 1 — Local Dry-Run Preview (Zero Network Traffic)**:
   ```powershell
   # Client preview (scrubs IPs, paths, URLs, tokens to [ip]/[path]/[url]/[redacted])
   & $client upload-logs --dry-run --json --description "<concise symptom without PII>"
   # Standalone / headless Host preview
   & $hostCli upload-logs --dry-run --json --description "<concise symptom without PII>"
   ```
   Verify the returned `payload` conforms to `POST /piulink/v1/diagnostics` (`schema: 1`, `events` `1..96`, `description <= 500` chars, UTF-8 body `<= 32768` bytes, zero personal identifiers), summarize the ERROR/WARN counts and event codes for the user, and request explicit confirmation.
2. **Stage 2 — Execute Upload After Explicit User Approval**:
   ```powershell
   # Client upload (when paired Host is online, automatically triggers joint Host upload over 48011 mTLS)
   & $client upload-logs --yes --json --description "<same concise symptom>"
   # Headless Host standalone or correlated upload
   & $hostCli upload-logs --yes --correlate <client-or-session-id> --json --description "<same concise symptom>"
   ```
   Share the returned **20-character lowercase hex `receipt`**.
   - **Mobile & Tablet Clients (Android / iOS / HarmonyOS)**: Guide the user to cycle in-stream **HUD** to **Detailed HUD** (`Off -> Simple -> Detailed`, 4 MiB rolling cap) while reproducing the issue, then tap **「上传诊断日志」** in Settings (Android: *Codec, HDR & Super Screen -> View Logs*; iOS: *Matte Settings -> View & Upload Diagnostic Logs* with MetricKit crash stacks; HarmonyOS: *About / Performance & Debug -> Diagnostic Log Upload*) and share the 20-character `receipt` (which automatically triggers joint Host upload when the paired Host is online).
   - **Upload Schema Guardrails (`POST /piulink/v1/diagnostics`)**: `schema: 1`; allowed `platform` (`windows-host`, `windows-client`, `macos-client`, `macos-host`, `linux-host`, `linux-client`, `android`, `ios`, `harmony-client`, `web`, `piulink-support`); `version` (`X.Y.Z`); optional `description` (`<= 500` runes); `events` (`1..96` allowlisted items such as `host.health`, `host.crash`, `host.log`, `diag.snapshot`, `connect.*`, `pair.*`, `p2p.*`, `display.*`, `stream.*`). Unknown fields return `HTTP 400 invalid_payload`.
3. **Authenticated Multi-Endpoint Receipt Query (`GET /piulink/v1/diagnostics`)**:
   When `PIULINK_DIAGNOSTICS_READ_TOKEN` is configured in the environment (keep the token in environment variables; never print it), correlate Host + Client receipts in one batch call:
   ```bash
   # Batch query (up to 8 receipts) or single receipt ($PIULINK_DIAGNOSTICS_URL/<receipt>?priority_only=1)
   curl -fsS -H "Authorization: Bearer $PIULINK_DIAGNOSTICS_READ_TOKEN" \
     "$PIULINK_DIAGNOSTICS_URL?receipts=<host_receipt>,<client_receipt>&priority_only=1"
   # Recent platform filter when receipt is unavailable:
   # $PIULINK_DIAGNOSTICS_URL?platform=android&min_level=warning&since=<unix_sec>&limit=10
   ```
   Check `reports[].summary` (`highestLevel`, `errorCount`, `warningCount`, `topError`, `hasCrash`, `hasConnectionFailure`) first, align `receivedAt` and `events[].time` (retaining `diag.snapshot` / `host.health` alongside `error`/`warning` events), and compare `platform` + `version` across both endpoints.

## 6. Platform & Schema Deep-Dive References (Load On Demand)

When deeper platform commands, MCP config snippets, or event schema details are needed, read the matching reference module relative to this `SKILL.md`:

- **[`references/windows-playbook.md`](references/windows-playbook.md)** — Complete Windows `piulink` & `piulink-host` subcommand reference (`bundle`, `qos-probe`, `routes`, `prefs`, `vdev`, `service`, `lease`, `recover-windows`, `logs --source`, `mcp`), MCP client configs (Claude Code / Codex / Cursor / Gemini CLI), and Windows log file paths.
- **[`references/linux-macos-mobile.md`](references/linux-macos-mobile.md)** — Linux (`piulink-linux-client` & `piulink-linux-host`, VA-API/NVENC, XWayland, `$XDG_STATE_HOME/piulink/host.log`), macOS (`piulink-mac --cli`, TCC Screen Recording/Accessibility, App Translocation, BlackHole 2ch, `piulink-diagnose-skill.zip`), and Android/iOS/HarmonyOS 20-char receipt correlation.
- **[`references/metrics-and-thresholds.md`](references/metrics-and-thresholds.md)** — Quantitative telemetry guide for `stream-hud.jsonl`, `stream-trace-<pid>.jsonl`, 24-packet `qos-probe`, `display-recovery.log` (`SESSION_RESP` / `CAPTURE_OK` / `RESIZE_VIDEO_OK`), and `POST /piulink/v1/diagnostics` schema & allowlisted event codes (`host.health`, `host.crash`, `host.log`, `diag.snapshot`, `connect.*`).
