# Telemetry Metrics, Thresholds & Diagnostics API Schema

This reference defines quantitative thresholds and JSON schemas for `doctor/check/summary` health verdicts, `stream-hud.jsonl`, `stream-trace-<pid>.jsonl`, 24-packet `qos-probe`, `display-recovery.log`, and the `POST/GET /piulink/v1/diagnostics` service.

---

## 1. Health Verdicts (`overallStatus`) & `--strict-exit` Contract

`doctor`, `check`, and `summary` evaluate subsystem checks into a top-level health contract:

| `overallStatus` | Standard Exit | `--strict-exit` | Meaning & AI Handling |
| --- | --- | --- | --- |
| `healthy` | `0` | `0` | Service running, ports listening on expected interfaces, display capture ready, zero blocking warnings. |
| `degraded` | `0` | `4` | Streamable with warnings (e.g., third-party firewall detected, virtual mic driver missing, elevated decode latency, or software encoder fallback). Execute `findings[].suggestedCommand`. |
| `unhealthy` | `0` | `3` | Blocking fault (e.g., `PiuLinkRustStream` stopped, base port or `48011` not listening, `DISPLAY_NOT_READY`). Resolve highest-severity item in `findings[]` first. |

Other deterministic CLI exit codes:
- `1`: Execution or operational error (e.g., `piulink-host probe` unreachable or `repair-desktop` failure).
- `2`: Client `piulink probe` unreachable, local UDP socket bind failed (`tunnel`/`qos-probe`), or non-interactive `upload-logs` invoked without `--yes`.
- `64`: Invalid CLI arguments or usage error.
- `130`: Interrupted by user (`Ctrl+C`).

---

## 2. `stream-hud.jsonl` & `stream-trace-<pid>.jsonl` Quantitative Guide

### File Lifecycle & Record Fields
- `stream-hud.jsonl` stores periodic HUD summaries; `stream-trace-<pid>.jsonl` (and `.1` rotation) stores 1 Hz detailed telemetry whenever **Detailed HUD** or `piulink trace on` is active, capped at **4 MiB** total rolling size.
- Core JSONL fields (`piulink hud-log --json` / `piulink trace-log --json`):
  ```json
  {
    "ts_ms": 1760000000000,
    "width": 2560,
    "height": 1440,
    "codec": "HEVC",
    "received_fps": 119.5,
    "rendered_fps": 119.2,
    "bitrate_mbps": 35.4,
    "rtt_ms": 4,
    "host_encode_ms": 2.8,
    "avg_decode_ms": 1.4,
    "queue_render_ms": 0.9
  }
  ```

### Stage-by-Stage Latency & Frame-Drop Attribution

| Metric | Healthy (60 FPS / 120 FPS) | Warning | Critical / Stutter | Root Cause & Remediation |
| --- | --- | --- | --- | --- |
| `host_encode_ms` | `<= 8.0 ms` / `<= 4.0 ms` | `8–12 ms` / `4–6.5 ms` | `> 12 ms` / `> 7 ms` | **Host GPU / CPU Encoder**: Check `piulink-host stream-log --json` for software fallback (`libx264`/`svt-av1`) or 4K/HDR GPU saturation. Select NVENC P1–P3 / AMF `ultralowlatency` / QSV `veryfast`, or reduce capture resolution. |
| `avg_decode_ms` | `<= 6.0 ms` / `<= 3.5 ms` | `6–10 ms` / `3.5–6 ms` | `> 10 ms` / `> 6 ms` | **Client Decoder**: Older GPU lacking HEVC 4:4:4 / AV1 hardware decode or thermal throttling. Run `piulink prefs set <host> --codec h264 --hdr off --json`. |
| `queue_render_ms` | `<= 8.0 ms` / `<= 4.5 ms` | `8–12 ms` / `4.5–8 ms` | `> 12 ms` / `> 8 ms` | **Client Render Queue / Compositor**: Refresh-rate mismatch (e.g., 60 Hz stream on 144 Hz panel with VSync fighting) or heavy background GPU load. Align FPS with display refresh or adjust VSync / Frame Pacing (`latency` vs `balanced`). |
| `received_fps` vs `rendered_fps` | Gap `< 1.5 fps` | Gap `2–5 fps` | Gap `> 5 fps` | **If `received_fps` is low**: Network loss (`qos-probe`) or Host capture throttle (10 Hz static desktop power-save is normal when screen is static!). **If `received_fps` is full (`60`) while `rendered_fps` drops**: Client decode/render bottleneck (`avg_decode_ms` / `queue_render_ms`). |
| `rtt_ms` | `<= 10 ms` (LAN) / `<= 35 ms` (WAN) | `35–70 ms` | `> 70 ms` or spikes | **Network Path**: Compare candidate routes via `piulink routes <host> --probe-all --json` and inspect `qos-probe` jitter. |

---

## 3. 24-Packet Real STUN UDP QoS Probe (`piulink qos-probe --json`)

`qos-probe` sends **24 RFC 5389 STUN Binding Requests** (`0x0001` with magic cookie `0x2112A442`, ~480 bytes total) in two waves:
1. **Baseline wave**: 8 paced packets establishing idle RTT and baseline loss.
2. **Burst wave**: 16 rapid packets testing router/ISP UDP queue policing under burst pressure.

### Output Schema
```json
{
  "udpSocketBindOk": true,
  "localUdpPort": 54120,
  "reachable": true,
  "target": "atipiu.org:3478",
  "totalSent": 24,
  "totalReceived": 24,
  "totalLossPct": 0,
  "avgRttMs": 14,
  "jitterMs": 5,
  "policedSuspected": false,
  "baseline": { "sent": 8, "received": 8, "lossPct": 0, "avgRttMs": 13, "minRttMs": 12, "maxRttMs": 15, "jitterMs": 3 },
  "burst":    { "sent": 16, "received": 16, "lossPct": 0, "avgRttMs": 14, "minRttMs": 12, "maxRttMs": 17, "jitterMs": 5 },
  "verdict": "healthy"
}
```

### Policing & Degradation Thresholds (`policedSuspected == true`)
`policedSuspected` triggers whenever **any** of the following holds:
- `burst.lossPct >= 15` (burst UDP drops from ISP/carrier QoS shaper or cellular NAT)
- `totalLossPct >= 10` (sustained link packet loss)
- `burst.avgRttMs > baseline.avgRttMs + 35` (bufferbloat / queue spike under burst)
- `jitterMs >= 45` (`maxRttMs - minRttMs >= 45 ms`, Wi-Fi roam/AWDL interference or congested uplink)

**Remediation**: Switch codec to `HEVC` (higher compression efficiency), lower target bitrate or set `--auto-bitrate stable`, prefer wired Ethernet / 5 GHz Wi-Fi, and run `piulink routes <host> --probe-all --json` to pick the lowest-jitter direct route.

---

## 4. Display Topology & Encoder Pipeline Alignment (`display-recovery.log` & `stream-host.log`)

When troubleshooting wrong aspect ratio, blurry scaling, black screen on Super Screen entry, or hot display switch glitches, align three checkpoints in chronological order:

1. **Host Display Topology (`piulink-host displays --json` → `display-recovery.log`)**:
   - `SESSION_RESP`: Requested session resolution, refresh rate, virtual display / Super Screen mode, and isolation intent negotiated over Companion `48011`.
   - `CAPTURE_OK`: Confirmed active Windows/OS desktop topology and target `captureIndex` / `deviceId` bound by the capture loop.
   - `RESIZE_VIDEO_OK`: Confirmed dynamic resolution or orientation hot-switch without tearing down the RTSP/ENet session.
2. **Host Capture & Encoder Selection (`piulink-host stream-log --json` → `stream-host.log`)**:
   - `Video capture route:` — `wgc` (Windows Graphics Capture) vs `ddx` (Desktop Duplication).
   - `Video encoder selected: <WxH>@<fps> (<codec>/<backend>)` — actual encoded frame dimensions and hardware/software backend.
   - `Video capture mode updated` / `Sent desktop frame 1:` — confirms first captured frame left the encoder after a mode transition.
   - `Live encoder bitrate ACK` — confirms dynamic auto-bitrate adjustment applied cleanly without encoder re-init stall.
3. **Client Decoded Frame (`piulink hud-log --json` → `stream-hud.jsonl`)**:
   - `latest.width x latest.height` and `latest.codec` — confirms what the Client decoder actually received and rendered.

---

## 5. `POST /piulink/v1/diagnostics` & `GET /piulink/v1/diagnostics` Contract

### Upload Contract (`POST /piulink/v1/diagnostics`)
- **Limits**: `Content-Type: application/json`, UTF-8 body `<= 32768` bytes (`32 KiB`), `schema == 1`, `description <= 500` Unicode scalar values (control chars stripped), `events` count `1..=96` (prioritizing `error` and `warning` events), each `detail <= 240` chars. Retention: **14 days**, up to **2048** reports.
- **Automatic Server & Client Scrubbing**: URLs (`http/https/piulink/rtsp/ws/wss`) → `[url]`; Bearer tokens & secret keys (`password`, `token`, `pin`, `invite`, `cookie`, `secret`, `jwt`, `hmac`, `authorization`) → `[redacted]`; emails → `[email]`; user filesystem & UNC paths → `[path]`; IPv4/IPv6 addresses (preserving `version`/`build`/`sdk` numbers) → `[ip]`.
- **Allowed `platform` values**:
  `windows-host`, `windows-client`, `macos-client`, `macos-host`, `linux-host`, `linux-client`, `android`, `ios`, `harmony-client` (aliases `harmony`/`harmonyos` normalize to `harmony-client`), `web`, `piulink-support`.
- **Allowed `events[]` fields** (`deny_unknown_fields` enforced — unknown keys return `HTTP 400 invalid_payload`):
  - Required: `time` (Unix epoch seconds `i64`), `code` (allowlisted event code string).
  - Optional: `level` (`debug` | `info` | `warning` | `error`), `port` (`i32`), `elapsedMs` (`i32`), `status` (`i32`), `reason` (allowlisted enum below), `symbol` (identifier regex `^[A-Za-z_$][A-Za-z0-9_.$]{0,158}$`, allowed on crash/error/snapshot/domain prefixes), `detail` (`<= 240` scrubbed chars), `value` (`i64`), `build` (version string).
- **Allowed `reason` enum**:
  `timeout`, `dns`, `refused`, `tls`, `unreachable`, `rejected`, `offline`, `invalid`, `protocol`, `unknown`, `cancelled`, `permission`, `busy`, `unsupported`, `codec`, `display`, `audio`, `service`, `nat`, `proxy`, `crash`, `not_installed`.

### Key Allowlisted Event Code Families

| Prefix / Code | Default Inferred Level | Diagnostic Meaning |
| --- | --- | --- |
| `diag.snapshot`, `host.health` | `info` (always retained in `priority_only=1`) | Coarse environment & Host readiness snapshot (`OS`, CPU cores, GPU/display summary, listener health). |
| `diag.joint_upload`, `diag.start` | `info` | Marks dual-end joint upload correlation (`48011` mTLS trigger) or diagnostic collection start. |
| `host.crash`, `crash.exception`, `crash.frame`, `crash.native_frame`, `crash.signal`, `exit.crash`, `exit.anr`, `exit.native`, `exit.memory` | `error` (`hasCrash: true`) | Host or Client process crash, native fault frame, Android ANR, or iOS MetricKit termination. |
| `host.service_stopped`, `host.port_blocked`, `host.credential_missing`, `host.gpu_error`, `host.pair_failed`, `host.display_inventory_failed` | `error` | Core Host readiness blockers: `PiuLinkRustStream` stopped, base/Companion port blocked, missing user control credential, or GPU encoder init failure. |
| `host.listener.external`, `host.listener.loopback`, `host.listener.absent`, `host.listener.check_failed` | `info` / `error` | Listener bind scope audit (`loopback` vs `external` dual-stack; `absent`/`check_failed` indicates bind conflict). |
| `host.log` | `info` / `warning` / `error` | Sanitized structured Host log entry (`prelogin`, `stream`, `recovery`, or `host` warning/error breadcrumb). |
| `connect.probe`, `connect.serverinfo`, `connect.pair`, `connect.auth`, `connect.rtsp`, `connect.video`, `connect.audio`, `connect.control`, `connect.input`, `connect.p2p`, `connect.frame`, `connect.stream`, `connect.ended` | `error` (when failed; `hasConnectionFailure: true`) | Pinpoints the exact handshake stage where connection failed; inspect `reason` (`timeout`, `refused`, `tls`, `rejected`, `nat`, `offline`), `port`, and `elapsedMs`. |
| `pair.started`, `pair.completed`, `pair.failed`, `pair.rejected` | `info` / `error` | Companion `48011` access-password / certificate pairing lifecycle. |
| `p2p.connected`, `p2p.stun_failed`, `p2p.ice_failed`, `p2p.relay_fallback` | `info` / `error` | P2P NAT traversal outcome across configured rendezvous/STUN servers. |
| `display.ready`, `display.prepare_failed`, `display.enable_failed`, `display.disable_failed`, `display.recovery_deferred`, `display.window_recovery_failed` | `info` / `error` | Virtual display (MttVDD / Super Screen) creation, topology switch, window migration, and desktop restore status. |
| `engine.process_present`, `engine.process_absent`, `engine.api_failed`, `engine.executable_not_found`, `engine.identity_failed`, `engine.stop_app_failed` | `info` / `error` | Streaming engine process lifecycle and local IPC / TLS identity checks. |
| `stream.start`, `stream.first_frame`, `stream.encode_failed`, `stream.decode_failed`, `stream.error`, `stream.ended`, `stream.hud.detailed_stats`, `stream.android.video_stalled`, `stream.android.decoder_recovery` | `info` / `warning` / `error` | End-to-end media pipeline milestones, Detailed HUD telemetry snapshots, and decoder stall/recovery events. |
| `transfer.host.*`, `transfer.android.*` | `info` / `warning` / `error` | Companion `48012` mTLS bidirectional file transfer authorization, payload streaming, and storage commit status. |

### Authenticated Query Parameters (`GET /piulink/v1/diagnostics`)
- Header: `Authorization: Bearer <PIULINK_DIAGNOSTICS_READ_TOKEN>` (returns `404` when server read token is unset).
- Single receipt: `GET /piulink/v1/diagnostics/<20-char-hex>?priority_only=1`
- Multi-endpoint batch (`1..=8` receipts): `GET /piulink/v1/diagnostics?receipts=<r1>,<r2>&priority_only=1`
- Recent filter: `GET /piulink/v1/diagnostics?platform=<platform>&min_level=warning&since=<unix_sec>&limit=10`
- `priority_only=1` retains `warning` + `error` events **plus** `diag.snapshot` and `host.health` context events, keeping token usage compact for AI root-cause analysis.
