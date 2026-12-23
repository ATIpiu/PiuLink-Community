---
name: piulink-remote-debug
description: Remote Windows host debugging playbook using PiuLink-RemoteAssist and assist/mc-shell.js. Trigger when diagnosing or fixing a remote Windows host's PiuLink Host/Client issues, P2P hole-punching, firewall rules, Windows services, or identity/pairing errors with live user consent.
---

# PiuLink Remote Windows Host Debugging Playbook

Use this skill whenever you need to inspect, diagnose, or apply minimal fixes on a **remote Windows host** (e.g. PiuLink Host/Client connection failures, P2P hole-punching, firewall/port/service issues, or identity/pairing errors) via `PiuLink-RemoteAssist` and `assist/mc-shell.js`.

## Safety & Privacy Practices

1. **Consent-Gated Session**: Connect after the remote user launches `PiuLink-RemoteAssist` and approves the local Chinese consent prompt.
2. **Keep Session Alive**: Keep the daemon session open throughout debugging, and run `close` once the remote user explicitly confirms the issue is resolved.
3. **Read-Only First**: Complete read-only diagnostics (Step 3) and identify the root cause before making any state changes.
4. **Minimal Incremental Patches**: Apply the smallest targeted fix needed.
   - Create a timestamped backup before editing `device-access.json` or `host-prefs.json`.
   - Preserve existing pairing certificates, device access entries, and user preferences.
5. **Zero Secret / PII Leaks**: Summarize only relevant error codes, service states, and masked/structural details in chat replies, keeping passwords, `PIULINK_MC_PASS`, bearer tokens, pairing keys, private IPs, invite links, and raw logs private.
6. **Live Verification**: After any patch or service restart, re-run targeted health/status checks to verify the fix live before reporting back.

---

## Step 0 — Fast Preflight & Device Discovery (Single Command)

Use the **native + MeshCentral** script in `piulink-support` (`C:\Users\15227\Documents\Codex\piulink-support\assist\mc-shell.js`). It supports both native `rust-*` devices (via `PIULINK_ASSIST_KEY`, decrypted in-memory from `%LOCALAPPDATA%\PiuLinkAssist\operator.dpapi`) and MeshCentral devices (via User env `PIULINK_MC_PASS_FILE`).

Run this **one** command first to list online devices and check port `18923` daemon state:

```powershell
$mcScript = "C:\Users\15227\Documents\Codex\piulink-support\assist\mc-shell.js"
$env:NODE_PATH = "C:\Users\15227\Documents\Codex\PiuLink\assist\node_modules"
if (-not $env:PIULINK_MC_PASS_FILE) {
  $env:PIULINK_MC_PASS_FILE = [Environment]::GetEnvironmentVariable("PIULINK_MC_PASS_FILE", "User")
}
$dpapiPath = "$env:LOCALAPPDATA\PiuLinkAssist\operator.dpapi"
if (Test-Path $dpapiPath) {
  $sec = Get-Content $dpapiPath | ConvertTo-SecureString
  $env:PIULINK_ASSIST_KEY = [Net.NetworkCredential]::new('', $sec).Password
}
try {
  node $mcScript devices
} finally {
  Remove-Item Env:PIULINK_ASSIST_KEY -ErrorAction SilentlyContinue
}
$portListener = Get-NetTCPConnection -LocalPort 18923 -State Listen -ErrorAction SilentlyContinue
[PSCustomObject]@{
  port18923Pid   = if ($portListener) { ($portListener | Select-Object -First 1).OwningProcess } else { $null }
  hasDaemonToken = Test-Path "$env:TEMP\piulink-mc-shell-18923.token"
} | Format-List
```

- **Fail fast if missing credentials**: If `PIULINK_MC_PASS_FILE` is empty or missing, stop immediately and ask the user. **Do NOT** waste turns searching the disk, `cmdkey /list`, `.ssh`, `Keys\PiuLink`, or `piulink-host status`.
- **Do NOT reuse a stale daemon**: If `port18923Pid` is non-null but `hasDaemonToken` is `False`, that daemon cannot be reused via `mc-shell.js exec`. Start the new daemon on another port (`--port 18924`) or confirm with the user before stopping the old PID.
- **Note on `PiuLink\assist\mc-shell.js`**: The older copy in `C:\Users\15227\Documents\Codex\PiuLink\assist\mc-shell.js` only supports MeshCentral and will NOT list native `rust-*` devices. Always prefer `piulink-support\assist\mc-shell.js` with `NODE_PATH` pointing to `C:\Users\15227\Documents\Codex\PiuLink\assist\node_modules`.

---

## Step 1 — Remote User Launch & Consent

Ask the remote user to:
1. Run the standalone **`PiuLink-RemoteAssist`** EXE (accept the Windows UAC prompt).
2. Click **「开始远程协助」** in the UI.
3. Watch for and **approve the local Chinese consent prompt** when the operator initiates the shell connection.

Proceed to `exec` once the user has launched the tool and `wait-ready` confirms `OPENED`.

---

## Step 2 — Connect via `assist/mc-shell.js`

All remote shell commands run through `assist/mc-shell.js` (daemon listening on `127.0.0.1:18923`).

### 2.1 List online devices

```powershell
node assist/mc-shell.js devices
```

Identify the target machine's `id` (and verify `"online": true`).

### 2.2 Start the persistent daemon

Launch `__daemon` as a background daemon (`IsDaemon: true` in `run_command`, so it stays alive across turns):

```powershell
node assist/mc-shell.js __daemon --id <NODE_ID> --shell ps
```

### 2.3 Wait for user consent & shell readiness

```powershell
node assist/mc-shell.js wait-ready
```

Wait until it outputs `{"ok":true,"shell":"ps","status":"OPENED"}`. If it returns `TIMEOUT_WAITING_FOR_CONSENT`, ask the user to check for the Chinese consent dialog and re-run `wait-ready` (or restart `__daemon` if closed).

### 2.4 Execute commands, interrupt, and close

```powershell
# Execute a PowerShell command (default timeout 15000 ms; pass --timeout <ms> for longer commands)
node assist/mc-shell.js exec "<POWERSHELL_COMMAND>" --timeout 15000

# Send Ctrl+C / interrupt if a remote command hangs
node assist/mc-shell.js interrupt

# ONLY after the user confirms debugging is complete:
node assist/mc-shell.js close
```

---

## Step 3 — Read-Only Diagnostics First

Run targeted read-only checks through `exec` before modifying anything. Keep outputs concise and focused on errors/state.

### 3.1 Windows Services, Processes, and Network Listeners

```powershell
# Services and processes
node assist/mc-shell.js exec "Get-Service *piu* | Format-Table Name,Status,StartType -AutoSize"
node assist/mc-shell.js exec "Get-Process *piu* -ErrorAction SilentlyContinue | Select-Object Name,Id,Path"

# Active TCP/UDP listeners (control, streaming, tunnel/ICE ports)
node assist/mc-shell.js exec "Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { `$_.LocalPort -in 48984,48989,49010,48011,48012 -or `$_.OwningProcess -in (Get-Process *piu* -ErrorAction SilentlyContinue).Id } | Format-Table LocalAddress,LocalPort,OwningProcess -AutoSize"
node assist/mc-shell.js exec "Get-NetUDPEndpoint -ErrorAction SilentlyContinue | Where-Object { `$_.OwningProcess -in (Get-Process *piu* -ErrorAction SilentlyContinue).Id } | Format-Table LocalAddress,LocalPort,OwningProcess -AutoSize"
```

### 3.2 PiuLink CLI Probes (`piulink-host` / `piulink`)

```powershell
# Host health, status, and P2P tunnel diagnostics
node assist/mc-shell.js exec "& `"`$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe`" doctor --json"
node assist/mc-shell.js exec "& `"`$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe`" status --json"

# Client/tunnel diagnostics (when P2P hole-punching or direct connection fails)
node assist/mc-shell.js exec "& `"`$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe`" tunnel --json"
```

### 3.3 Logs & Windows Event Viewer (ERROR / WARN Only)

```powershell
# Tail recent errors/warnings from stream-host.log (avoid dumping full log)
node assist/mc-shell.js exec "Get-ChildItem `"`$env:ProgramData\ATIPiu Labs`" -Filter stream-host.log -Recurse -ErrorAction SilentlyContinue | ForEach-Object { Get-Content `$_.FullName -Tail 200 | Select-String -Pattern 'ERROR|WARN|fail|denied|timeout|panic' -CaseSensitive:`$false | Select-Object -Last 40 }"

# Windows Application/System Event Log errors related to PiuLink or service crashes
node assist/mc-shell.js exec "Get-WinEvent -FilterHashtable @{LogName='Application','System'; Level=1,2,3; StartTime=(Get-Date).AddHours(-6)} -ErrorAction SilentlyContinue | Where-Object { `$_.Message -match 'PiuLink|RustStream|ATIPiu' } | Select-Object -First 20 TimeCreated,LogName,Id,LevelDisplayName,Message | Format-List"
```

---

## Step 4 — Minimal Incremental Patching & Live Verification

Once the root cause is confirmed:

1. **Back up config files before any edit** (especially `device-access.json` and `host-prefs.json`):
   ```powershell
   node assist/mc-shell.js exec "Copy-Item `"`$env:ProgramData\ATIPiu Labs\PiuLink Host\device-access.json`" `"`$env:ProgramData\ATIPiu Labs\PiuLink Host\device-access.json.bak.`$(Get-Date -Format yyyyMMddHHmmss)`" -ErrorAction SilentlyContinue"
   node assist/mc-shell.js exec "Copy-Item `"`$env:ProgramData\ATIPiu Labs\PiuLink Host\host-prefs.json`" `"`$env:ProgramData\ATIPiu Labs\PiuLink Host\host-prefs.json.bak.`$(Get-Date -Format yyyyMMddHHmmss)`" -ErrorAction SilentlyContinue"
   ```
2. **Apply the minimal fix** (e.g. add missing firewall rule, restart `PiuLinkRustStream` / host service, update a single key in JSON while preserving all other entries, or replace a single binary).
3. **Verify live immediately**:
   - Re-run `Get-Service *piu*`, `piulink-host status --json`, `piulink-host doctor --json`, or `piulink tunnel --json`.
   - Confirm the target listener/port or P2P state is healthy and no new `ERROR` lines appear in `stream-host.log`.
4. **Report to user without secrets**: Summarize the root cause, exact minimal change applied, and post-fix verification status. Keep the `mc-shell.js` session open until the user confirms everything works and says it is okay to close.
