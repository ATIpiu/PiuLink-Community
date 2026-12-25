# Windows Diagnostic Playbook (`piulink` & `piulink-host`)

This reference covers the full pure-Rust Windows Client (`piulink.exe`) and Windows Host (`piulink-host.exe`) diagnostic command surface, built-in stdio MCP configuration, multi-source log locations, and deep-water remediation workflows.

---

## 1. Locating Binaries

Standard Windows Suite installation paths:

```powershell
$client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
```

Per-user / portable fallback locations:

```powershell
# Per-user local installation
$clientLocal = "$env:LOCALAPPDATA\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostLocal   = "$env:LOCALAPPDATA\ATIPiu Labs\PiuLink Host\piulink-host.exe"

# Running directly from a pure-Rust source checkout
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- doctor --json
cargo run --manifest-path apps/windows-host/rust-host/Cargo.toml --release --bin piulink-host -- summary --json
```

---

## 2. Windows Client CLI (`piulink.exe`) Reference

Every read-only probe is single-shot, stateless, and supports `--json`:

| Subcommand | Purpose & Key Options |
| --- | --- |
| `bundle [--with-local-host\|--no-local-host] [--out FILE] [--json]` | **Recommended first step**: Exports a sanitized offline bundle combining Client `doctor`, recent `stream-hud.jsonl` records, `stream-trace-<pid>.jsonl` records, and co-located `piulink-host summary --json` (auto-detected when installed). |
| `doctor [--strict-exit] [--json]` | One-shot Client health verdict (`overallStatus`, `findings[].suggestedCommand`), version, coarse env, saved host count, custom port, latest HUD summary, recent stream events, ERROR/WARN events, and trace state. |
| `status [--json]` | Quick view of client version, coarse environment string, saved host count, and custom port setting. |
| `diagnose [--json] [--upload] [--dry-run] [--yes] [--description TEXT]` | Outputs anonymized app-only diagnostic events; combine with `--upload --dry-run` for local upload preview, then `--upload --yes` after user confirmation. |
| `upload-logs [--json] [--dry-run] [--yes] [--description TEXT]` | Two-phase privacy-confirmed log upload (`--dry-run` previews exact payload locally; `--yes` uploads and triggers joint Host upload over `48011` mTLS when online). |
| `qos-probe [host[:port]] [--json]` | Sends 24 real RFC 5389 STUN UDP Binding Requests (8 baseline + 16 burst, ~480 B) to measure packet loss, RTT, jitter, and UDP rate-limiting (`policedSuspected`). Returns exit `2` when UDP is unreachable. |
| `tunnel [--json]` | Verifies local ephemeral UDP socket bind, single-packet STUN UDP Binding reachability, and STUN TCP fallback latency. |
| `hud-log [--lines N] [--json]` | Tail-reads `stream-hud.jsonl` (`1..200` lines, default `20`) and computes `latest` decoded `width x height`, `codec`, `received_fps`, `rendered_fps`, `bitrate_mbps`, `rtt_ms`, `host_encode_ms`, `avg_decode_ms`, and `queue_render_ms`. |
| `trace <on\|off\|status\|clear> [--json]` | Enables, disables, inspects, or clears per-second detailed stream trace capture (`debug-trace.flag` / `PIULINK_STREAM_TRACE=1`). |
| `trace-log [--lines N] [--json]` | Reads the latest `stream-trace-<pid>.jsonl` records (`1..200` lines, default `30`) alongside total file count and byte usage. |
| `stream-stats [--json]` | Filters recent anonymized diagnostic events to stream, decoder, FPS, and bitrate signals. |
| `logs [--lines N] [--json]` | Prints the most recent (`1..200`, default `30`) anonymized Client diagnostic events. |
| `routes <host> [--probe-all] [--json]` | Lists saved candidate endpoints (LAN IPv4/IPv6, Tailscale/VPN, P2P invite route) for `<host>` and optionally probes reachability & latency across every route in parallel. |
| `parse-invite <invite> [--json]` | Validates and decodes a `piulink://` or invite string locally (checking syntax, expiry window, rendezvous nodes, and port metadata without mutating saved hosts). |
| `prefs <show\|get\|set\|reset> [host] [options] [--json]` | Inspects or updates global / per-host streaming preferences (e.g., `--resolution 1920x1080`, `--fps 60`, `--bitrate 25000`, `--auto-bitrate balanced\|stable\|quality`, `--codec auto\|h264\|hevc\|av1`, `--hdr on\|off`, `--vsync on\|off`). |
| `hosts [--json]` | Lists saved Host profiles (`name`, `address`, `id`). |
| `discover [--json]` | Runs mDNS / LAN discovery for active PiuLink Hosts. |
| `probe <host[:port]> [--json]` | Checks GameStream TCP / `/serverinfo` reachability on `<host>` (exit `0` reachable, `2` unreachable). |
| `apps <host> [--json]` | Lists published applications on a paired Host. |
| `displays <host> [--json]` | Queries Companion mTLS display inventory (`physical` vs `virtual`, supported modes, bounds, scale) on a paired Host. |
| `stream <host> <app> [options]` | Launches an interactive streaming session (`--resolution`, `--fps`, `--bitrate`, `--display-id`, `--display-mode windowed\|fullscreen\|borderless`, `--auto-bitrate`, `--password-stdin`). |
| `quit <host>` | Requests a paired Host to close the active streamed application. |
| `wake <host> [mac]` | Sends a Wake-on-LAN magic packet using the profile's stored MAC or explicit `[mac]`. |
| `skill <show\|status\|install> [options] [--json]` | Prints, checks, or installs `piulink-diagnose` (`--agent claude\|codex\|cursor\|gemini\|agents\|all` or `--path <dir>`). |
| `mcp` | Starts the built-in zero-dependency Model Context Protocol (MCP) server over `stdio`, exposing read-only Client diagnostic and consented upload tools. |
| `version [--json]` | Displays `piulink` version, OS, and CPU architecture. |

---

## 3. Windows Host CLI (`piulink-host.exe`) Reference

Run on the Windows Host machine under the configured user account (elevated PowerShell is only needed when starting/restarting the Windows service or installing kernel/virtual drivers):

| Subcommand | Purpose & Key Options |
| --- | --- |
| `summary [--strict-exit] [--json] [--pipe-name <name>]` | **Recommended Host first step**: One-shot consolidated Host health verdict (`overallStatus`, `findings[]`), `PiuLinkRustStream` service state, derived ports & Companion `48011`, display topology, recovery log tail, and latest encoder selection. |
| `check [--strict-exit] [--json] [--pipe-name <name>]` | Full connection & environment self-check: Windows service, IPv4/IPv6 listeners, firewall rules (`FIREWALL_*` codes), audio output & virtual mic readiness, UDP/tunnel bind, and GPU adapters. |
| `doctor [--strict-exit] [--json]` | Deep engine, network, firewall, GPU encoder, and display topology diagnostic snapshot. |
| `status [--json] [--pipe-name <name>]` | Queries the live Host over local named pipe for readiness, invite toggle, base port, active stream count, and SHA-256 certificate fingerprint. |
| `displays [--lines <n>] [--json]` | Enumerates active physical/virtual displays (`captureIndex`, `deviceId`, `kind`, `width`, `height`, `refreshRate`, `scalePercent`, `bounds`) plus tail of `display-recovery.log` and virtual-driver install warnings. |
| `stream-log [--lines <n>] [--json]` | Summarizes `stream-host.log` (`lastEncoder`, `lastCaptureRoute`, `lastModeUpdate`, `lastBitrateAck`, `errors[]`, `warnings[]`) and returns tail lines. |
| `port [--json]` | Shows configured base HTTP port (default `48989`), all derived streaming ports, and fixed Companion ports (`48011` control / `48012` transfer). |
| `set-port <1024-65514\|default>` | Updates the base HTTP port (avoiding reserved `48011–48013`) or restores `48989`; follow with `piulink-host service restart --json`. |
| `vdev [status\|create-vdd\|disable-vdd\|install-vdd\|install-mic] [--json]` | Inspects or manages MttVDD virtual display adapter and PiuLinkMic virtual microphone driver state. |
| `service [status\|start\|stop\|restart\|refresh] [--json]` | Inspects or controls the `PiuLinkRustStream` Windows service and triggers live configuration refresh. |
| `lease [status\|reset] [--json] [--pipe-name <name>]` | Inspects active 6-hour exclusive display/super-screen leases or resets stale leases left behind after an abrupt network drop. |
| `recover-windows [--json] [--pipe-name <name>]` | Migrates application windows stranded on detached or virtual secondary displays back onto the active primary monitor. |
| `repair-desktop [--json] [--pipe-name <name>]` | Executes full desktop display topology restoration (re-enabling physical monitors and restoring saved resolution, refresh rate, and DPI scale). |
| `end-stream [--json] [--pipe-name <name>]` | Cleanly terminates the active Host streaming session and releases session resources. |
| `prefs [show\|set\|reset] [options] [--json]` | Reads or updates Host configuration preferences (encoder backend, capture method `wgc`/`ddx`, super-screen isolation, 10Hz idle throttle, public P2P toggle). |
| `invite [status\|create\|revoke] [--json]` | Checks external P2P direct-invite status, generates a short-lived invite link (requires access password), or revokes active invites. |
| `devices [list\|trust\|untrust\|disconnect\|remove] [id] [--json]` | Audits paired client certificates, toggles auto-trust vs per-session approval, disconnects an active peer, or revokes pairing. |
| `approvals [list\|approve\|reject] [id] [--json]` | Lists or resolves pending incoming session connection approval requests. |
| `probe <host[:port]> [--json]` | Probes TCP and `/serverinfo` reachability of a target Host from the Host machine. |
| `logs [--source <all\|stream\|host\|prelogin\|crash\|recovery>] [--level <all\|warn\|error>] [--lines <n>] [--json]` | Multi-source Host log reader with built-in source routing and `warn`/`error` severity filtering. |
| `upload-logs [--dry-run] [--yes] [--correlate <id>] [--description <text>] [--json]` | Two-phase privacy-confirmed Host diagnostic upload (`--dry-run` local preview first; `--yes` after user approval, optionally linking `--correlate <id>` to a Client receipt/session). |
| `mcp` | Starts the built-in zero-dependency Host MCP server over `stdio`, exposing structured Host diagnostics and recovery tools to AI agents. |
| `version [--json]` | Displays `piulink-host` version and build target. |

---

## 4. Zero-Dependency MCP Client Configuration

Both `piulink.exe mcp` and `piulink-host.exe mcp` speak standard JSON-RPC 2.0 MCP over `stdio` with zero external runtime dependencies.

### Claude Code (`.mcp.json` or `~/.claude.json`)

```json
{
  "mcpServers": {
    "piulink-client": {
      "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Client\\piulink.exe",
      "args": ["mcp"]
    },
    "piulink-host": {
      "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Host\\piulink-host.exe",
      "args": ["mcp"]
    }
  }
}
```

### OpenAI Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.piulink_client]
command = 'C:\Program Files\ATIPiu Labs\PiuLink Client\piulink.exe'
args = ["mcp"]

[mcp_servers.piulink_host]
command = 'C:\Program Files\ATIPiu Labs\PiuLink Host\piulink-host.exe'
args = ["mcp"]
```

### Cursor (`.cursor/mcp.json`) & Gemini CLI (`~/.gemini/settings.json`)

Use the exact same `mcpServers` JSON block shown above for Claude Code. Register `piulink-client` on controlling PCs, `piulink-host` on headless/controlled Windows hosts, or both on all-in-one suite machines.

---

## 5. Windows Multi-Source Log Directory Map

Prefer querying via `piulink` / `piulink-host` CLI filters (`--level warn`, `--lines 30`, `--json`) so paths and tokens are automatically scrubbed. For local root-cause inspection, logs reside under:

| Component / Source Flag | Windows Path Pattern | Rolling Cap & Purpose |
| --- | --- | --- |
| Client HUD (`hud-log`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Client\logs\stream-hud.jsonl` | Latest decoded resolution, codec, FPS, bitrate, RTT, `host_encode_ms`, `avg_decode_ms`, `queue_render_ms`. |
| Client Per-Second Trace (`trace-log`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Client\logs\stream-trace-<pid>.jsonl` (`.1`) | Written while Detailed HUD or `piulink trace on` is active; capped at **4 MiB** rolling limit. |
| Host Stream Engine (`--source stream`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Host\logs\stream-host.log` or `%ProgramData%\PiuLink\logs\stream-host.log` | Encoder initialization (`Video encoder selected`), capture backend (`wgc`/`ddx`), dynamic bitrate ACKs, audio/virtual-mic status. |
| Host Control & Companion (`--source host`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Host\logs\host.log` | Companion `48011`/`48012` mTLS handshakes, pairing, lease lifecycle, P2P invite runner. |
| Display Recovery Journal (`--source recovery`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Host\display-recovery.log` (or `%ProgramData%\PiuLink\display-recovery.log`) | Physical/virtual topology checkpoints (`SESSION_RESP`, `CAPTURE_OK`, `RESIZE_VIDEO_OK`) and restore transactions. |
| Pre-Login / Lock-Screen (`--source prelogin`) | `%ProgramData%\PiuLink\logs\prelogin.log` | Winlogon / Session 0 lock-screen capture helper and `48011` auto-unlock diagnostics. |
| Crash Diagnostics (`--source crash`) | `%LOCALAPPDATA%\ATIPiu Labs\PiuLink Host\logs\crash*.log` & `%ProgramData%\PiuLink\logs\crash*.log` | Unhandled panic / exception breadcrumbs and process exit summaries. |
| Engine Config (`sunshine.conf`) | `%LOCALAPPDATA%\PiuLink\RustHost\sunshine.conf` | Active video capture backend, hardware encoder selection, FEC, and port overrides. |

---

## 6. Windows Deep-Water Recovery Recipes

### Recipe A — Post-Disconnect Black Physical Screen or Missing Windows
```powershell
# 1. Inspect current display inventory, recovery log, and exclusive lease state
& $hostCli displays --lines 25 --json
& $hostCli lease status --json

# 2. Release any stale 6-hour exclusive display lease and restore physical topology
& $hostCli lease reset --json
& $hostCli repair-desktop --json

# 3. Pull any windows stranded on virtual coordinates back to the primary display
& $hostCli recover-windows --json
```

### Recipe B — Lock-Screen / Pre-Login Black Screen
```powershell
# 1. Check pre-login warnings, crash breadcrumbs, and service state
& $hostCli logs --source prelogin --level warn --lines 40 --json
& $hostCli logs --source crash --lines 20 --json
& $hostCli service status --json

# 2. Restart the pure-Rust streaming service cleanly if stuck after GPU driver reset
& $hostCli service restart --json
& $hostCli summary --strict-exit --json
```

### Recipe C — Reproducing Transient Stutter with Per-Second Trace
```powershell
# 1. Enable trace and baseline UDP QoS before reproducing
& $client trace on --json
& $client qos-probe --json

# 2. Reproduce stutter for 15–30 seconds in stream, then capture aligned telemetry
& $client trace-log --lines 30 --json
& $client hud-log --lines 20 --json
& $hostCli stream-log --lines 30 --json

# 3. Turn trace off when done so disk writes stop immediately
& $client trace off --json
```
