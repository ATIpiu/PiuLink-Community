[CmdletBinding()]
param(
    [string]$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
)

$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------
# PiuLink Rust Architecture Dependency Boundary Checker
#
# Enforces strict unidirectional layering rules across all Rust crates under
# `engines/rust/` and `apps/windows-client/file-transfer/`:
#   1. Every discovered Cargo.toml under `engines/rust/` must be registered
#      so new crates cannot silently bypass layering boundaries.
#   2. Every crate's normal dependencies (both `[dependencies]` and
#      `[target.<cfg>.dependencies]`, including renamed `package = "..."`
#      aliases and `[dependencies.<name>]` subtables) are checked against
#      forbidden cross-layer / reverse-layer dependencies.
#   3. Internal crate dependency edges must form an acyclic graph (DAG).
# ---------------------------------------------------------------------------

function Strip-TomlComment {
    param([string]$Line)
    $inSingle = $false
    $inDouble = $false
    $escaped = $false
    for ($i = 0; $i -lt $Line.Length; $i++) {
        $ch = $Line[$i]
        if ($inDouble) {
            if ($escaped) {
                $escaped = $false
            } elseif ($ch -eq '\') {
                $escaped = $true
            } elseif ($ch -eq '"') {
                $inDouble = $false
            }
        } elseif ($inSingle) {
            if ($ch -eq "'") {
                $inSingle = $false
            }
        } else {
            if ($ch -eq '"') {
                $inDouble = $true
            } elseif ($ch -eq "'") {
                $inSingle = $true
            } elseif ($ch -eq '#') {
                return $Line.Substring(0, $i)
            }
        }
    }
    return $Line
}

function Parse-CargoManifest {
    param([string]$ManifestPath)

    $lines = [IO.File]::ReadAllLines($ManifestPath)
    $packageName = $null
    $currentSection = ''
    $currentScope = $null      # 'default' or 'target:<cfg>'
    $currentSubDep = $null     # non-null when inside [dependencies.<name>] or [target.<cfg>.dependencies.<name>]
    $bracketDepth = 0
    $braceDepth = 0
    $dependencies = [System.Collections.Generic.List[object]]::new()

    foreach ($rawLine in $lines) {
        $line = (Strip-TomlComment $rawLine).Trim()
        if ([string]::IsNullOrWhiteSpace($line)) { continue }

        # Skip continuation lines inside multi-line arrays/inline tables.
        if ($bracketDepth -gt 0 -or $braceDepth -gt 0) {
            foreach ($ch in $line.ToCharArray()) {
                if ($ch -eq '[') { $bracketDepth++ }
                elseif ($ch -eq ']') { if ($bracketDepth -gt 0) { $bracketDepth-- } }
                elseif ($ch -eq '{') { $braceDepth++ }
                elseif ($ch -eq '}') { if ($braceDepth -gt 0) { $braceDepth-- } }
            }
            continue
        }

        # Section header: [section] or [[array-of-tables]]
        if ($line -match '^\[([^\[\]]+)\]$') {
            $header = $Matches[1].Trim()
            $currentSection = $header
            $currentScope = $null
            $currentSubDep = $null

            if ($header -eq 'dependencies') {
                $currentScope = 'default'
            } elseif ($header -match '^dependencies\.([A-Za-z0-9_\-]+)$') {
                $currentScope = 'default'
                $currentSubDep = $Matches[1]
                $dependencies.Add([PSCustomObject]@{
                    Name  = $currentSubDep
                    Alias = $currentSubDep
                    Scope = $currentScope
                })
            } elseif ($header -match '^target\.(.+)\.dependencies$') {
                $cfg = $Matches[1].Trim().Trim("'", '"')
                $currentScope = "target:$cfg"
            } elseif ($header -match '^target\.(.+)\.dependencies\.([A-Za-z0-9_\-]+)$') {
                $cfg = $Matches[1].Trim().Trim("'", '"')
                $currentScope = "target:$cfg"
                $currentSubDep = $Matches[2]
                $dependencies.Add([PSCustomObject]@{
                    Name  = $currentSubDep
                    Alias = $currentSubDep
                    Scope = $currentScope
                })
            }
            continue
        } elseif ($line -match '^\[\[.+?\]\]$') {
            $currentSection = $line
            $currentScope = $null
            $currentSubDep = $null
            continue
        }

        # Package name under [package]
        if ($currentSection -eq 'package' -and $line -match '^name\s*=\s*["'']([^"'']+)["'']') {
            $packageName = $Matches[1]
            continue
        }

        # Handle `package = "real-crate-name"` inside [dependencies.<alias>] subtables
        if ($null -ne $currentSubDep) {
            if ($line -match '^package\s*=\s*["'']([^"'']+)["'']') {
                $realName = $Matches[1]
                $dependencies.Add([PSCustomObject]@{
                    Name  = $realName
                    Alias = $currentSubDep
                    Scope = $currentScope
                })
            }
            continue
        }

        # Handle `dep = ...` entries inside [dependencies] or [target.<cfg>.dependencies]
        if ($null -ne $currentScope -and $line -match '^([A-Za-z0-9_\-]+)\s*=\s*(.+)$') {
            $depKey = $Matches[1]
            $depValue = $Matches[2].Trim()

            $dependencies.Add([PSCustomObject]@{
                Name  = $depKey
                Alias = $depKey
                Scope = $currentScope
            })

            # Detect renamed crate: `alias = { package = "real-name", ... }`
            if ($depValue -match '\bpackage\s*=\s*["'']([^"'']+)["'']') {
                $realName = $Matches[1]
                if ($realName -ne $depKey) {
                    $dependencies.Add([PSCustomObject]@{
                        Name  = $realName
                        Alias = $depKey
                        Scope = $currentScope
                    })
                }
            }

            # Track multi-line brackets/braces for the value expression.
            foreach ($ch in $depValue.ToCharArray()) {
                if ($ch -eq '[') { $bracketDepth++ }
                elseif ($ch -eq ']') { if ($bracketDepth -gt 0) { $bracketDepth-- } }
                elseif ($ch -eq '{') { $braceDepth++ }
                elseif ($ch -eq '}') { if ($braceDepth -gt 0) { $braceDepth-- } }
            }
        }
    }

    if ([string]::IsNullOrWhiteSpace($packageName)) {
        throw "Could not determine [package].name in $ManifestPath"
    }

    return [PSCustomObject]@{
        Name         = $packageName
        Path         = $ManifestPath
        Dependencies = $dependencies
    }
}

function Normalize-CrateName {
    param([string]$Name)
    return $Name.ToLowerInvariant().Replace('_', '-')
}

# ---------------------------------------------------------------------------
# Registered crates and layering boundary rules
# ---------------------------------------------------------------------------

$expectedManifests = [ordered]@{
    'piulink-stream-rate'    = 'engines/rust/Cargo.toml'
    'piulink-client-core'    = 'engines/rust/client-core/Cargo.toml'
    'piulink-wire'           = 'engines/rust/integration/wire/Cargo.toml'
    'piulink-tunnel'         = 'engines/rust/tunnel/Cargo.toml'
    'piulink-client-engine'  = 'engines/rust/client-engine/Cargo.toml'
    'piulink-stream-host'    = 'engines/rust/host/Cargo.toml'
    'piulink-windows-player' = 'engines/rust/integration/windows-player/Cargo.toml'
    'piulink-macos-capture'  = 'engines/rust/integration/macos-host/Cargo.toml'
    'moonlight-core'         = 'engines/rust/integration/android-core/Cargo.toml'
    'piulink-android-host'   = 'engines/rust/integration/android-host/Cargo.toml'
    'piulink-stream-core'    = 'engines/rust/integration/portable/Cargo.toml'
    'piulink-web-host'       = 'engines/rust/web-session/Cargo.toml'
    'piulink-apple-app'      = 'engines/rust/apple-app/Cargo.toml'
    'piulink-file-transfer'  = 'apps/windows-client/file-transfer/Cargo.toml'
    'piulink-windows-client' = 'apps/windows-client/rust-client/Cargo.toml'
    'piulink-matte-ui'       = 'crates/piulink-matte-ui/Cargo.toml'
    'piulink-host-core'      = 'crates/piulink-host-core/Cargo.toml'
    'piulink-client-app'     = 'crates/piulink-client-app/Cargo.toml'
    'piulink-windows-host'   = 'apps/windows-host/rust-host/Cargo.toml'
    'piulink-linux-host'     = 'apps/linux-host/rust-host/Cargo.toml'
    'piulink-linux-client'   = 'apps/linux-client/rust-client/Cargo.toml'
    'piulink-linux-player'   = 'engines/rust/integration/linux-player/Cargo.toml'
    'piulink-linux-suite'    = 'apps/linux-suite/rust-suite/Cargo.toml'
    'piulink-macos-player'   = 'engines/rust/integration/macos-player/Cargo.toml'
    'nix'                    = 'engines/rust/integration/portable/nix-shim/Cargo.toml'
}

# Each rule entry defines:
#   Forbidden        : forbidden in ALL dependency sections (default + target)
#   ForbiddenDefault : additionally forbidden in non-exempt sections (optional)
#   AllowInScopes    : hashtable of dep -> allowed target scopes for ForbiddenDefault
$layerRules = @{
    # Leaf rate-control crate: must not depend on any other internal crate or OS/async runtimes
    'piulink-stream-rate' = @{
        Forbidden = @(
            'piulink-client-core', 'piulink-wire', 'piulink-tunnel', 'piulink-client-engine',
            'piulink-stream-host', 'piulink-windows-player', 'piulink-macos-capture',
            'piulink-web-host', 'piulink-file-transfer', 'moonlight-core', 'piulink-stream-core',
            'piulink-windows-client',
            'tokio', 'windows', 'windows-sys'
        )
    }

    # Pure crypto/pairing/protocol leaf crate
    'piulink-client-core' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-tunnel', 'piulink-wire',
            'piulink-windows-player', 'piulink-macos-capture', 'piulink-web-host',
            'piulink-file-transfer', 'moonlight-core', 'piulink-stream-core',
            'piulink-windows-client',
            'tokio', 'windows', 'windows-sys'
        )
    }

    # Wire protocol crate: depends on client-core; tunnel is forbidden unconditionally
    # (currently permitted only under Android target cfg for the legacy JNI wire bridge).
    'piulink-wire' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'piulink-file-transfer',
            'moonlight-core', 'piulink-stream-core', 'piulink-windows-client',
            'tokio', 'windows', 'windows-sys'
        )
        ScopedForbidden = @{
            'piulink-tunnel' = @('target:cfg(target_os = "android")')
        }
    }

    # Transport / P2P tunnel crate: must not depend on host, client-engine, players, or wire
    'piulink-tunnel' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'piulink-file-transfer',
            'moonlight-core', 'piulink-stream-core', 'piulink-wire',
            'piulink-windows-client'
        )
    }

    # Unified cross-platform client engine: must not depend on host, platform shells, or Win32 crates
    'piulink-client-engine' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-windows-player', 'piulink-macos-capture',
            'piulink-web-host', 'piulink-file-transfer', 'moonlight-core', 'piulink-stream-core',
            'piulink-windows-client',
            'windows', 'windows-sys'
        )
    }

    # Unified streaming host: must not depend on client-engine or client shells
    'piulink-stream-host' = @{
        Forbidden = @(
            'piulink-client-engine', 'piulink-windows-player', 'moonlight-core',
            'piulink-stream-core', 'piulink-wire', 'piulink-web-host', 'piulink-windows-client'
        )
    }

    # Windows player shell: must not depend on host crates
    'piulink-windows-player' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-macos-capture', 'piulink-web-host',
            'moonlight-core', 'piulink-stream-core'
        )
    }

    # macOS host capture integration: must not depend on host binary, client-engine, or Win32
    'piulink-macos-capture' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'moonlight-core', 'piulink-stream-core', 'piulink-web-host', 'piulink-windows-client',
            'windows', 'windows-sys'
        )
    }

    # Android JNI client integration: must not depend on host crates or Win32
    'moonlight-core' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-windows-player', 'piulink-macos-capture',
            'piulink-web-host', 'piulink-windows-client',
            'windows', 'windows-sys'
        )
    }

    # Android Phone Host protocol crate: must not depend on desktop host/client shells or Win32
    'piulink-android-host' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client',
            'windows', 'windows-sys'
        )
    }

    # Portable (iOS/OHOS) client integration: must not depend on host crates or Win32
    'piulink-stream-core' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-windows-player', 'piulink-macos-capture',
            'piulink-web-host', 'moonlight-core', 'piulink-windows-client',
            'windows', 'windows-sys'
        )
    }

    # Browser WebRTC session bridge: must not depend on native host or client engines
    'piulink-web-host' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'piulink-macos-capture', 'moonlight-core', 'piulink-stream-core', 'piulink-windows-client'
        )
    }

    # Standalone file transfer library: must stay independent of streaming/tunnel/tokio/windows
    'piulink-file-transfer' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-tunnel',
            'piulink-wire', 'piulink-client-core', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client',
            'tokio', 'windows'
        )
    }

    # Shared Matte Glass UI tokens / SVG / i18n / motion leaf crate
    'piulink-matte-ui' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-tunnel',
            'piulink-wire', 'piulink-client-core', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-file-transfer', 'piulink-client-app',
            'piulink-host-core', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'tokio', 'windows', 'windows-sys'
        )
    }

    # Shared pure-Rust Host core contracts, pairing, IPC & Win32 service helpers
    'piulink-host-core' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-client-engine', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'piulink-client-app', 'piulink-matte-ui', 'tokio'
        )
    }

    # Shared client application contracts & persistence leaf crate
    'piulink-client-app' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'tokio', 'windows', 'windows-sys'
        )
    }

    # Pure-Rust Apple (macOS/iOS) client app core
    'piulink-apple-app' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-windows-player',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-linux-host', 'piulink-linux-client',
            'windows', 'windows-sys'
        )
    }

    # Pure-Rust Windows unified client desktop shell & CLI (embeds local host management via piulink-host-core)
    'piulink-windows-client' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-windows-host',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-linux-host', 'piulink-linux-client',
            'piulink-apple-app'
        )
    }

    # Pure-Rust Windows host tray app, CLI, share target & restore bundle
    'piulink-windows-host' = @{
        Forbidden = @(
            'piulink-client-engine', 'piulink-windows-player', 'piulink-macos-capture',
            'moonlight-core', 'piulink-stream-core', 'piulink-windows-client',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'piulink-client-app'
        )
    }

    # Pure-Rust Linux host companion & system daemon
    'piulink-linux-host' = @{
        Forbidden = @(
            'piulink-client-engine', 'piulink-windows-player', 'piulink-macos-capture',
            'moonlight-core', 'piulink-stream-core', 'piulink-windows-client',
            'piulink-windows-host', 'piulink-linux-client', 'piulink-apple-app',
            'windows', 'windows-sys'
        )
    }

    # Pure-Rust Linux desktop client shell
    'piulink-linux-client' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-windows-host',
            'piulink-windows-player', 'piulink-windows-client', 'piulink-macos-capture',
            'piulink-web-host', 'moonlight-core', 'piulink-stream-core',
            'piulink-linux-host', 'piulink-apple-app',
            'windows', 'windows-sys'
        )
    }

    # Pure-Rust Linux video/input player binary
    'piulink-linux-player' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-windows-host',
            'piulink-windows-player', 'piulink-windows-client', 'piulink-macos-capture',
            'piulink-macos-player', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-linux-host', 'piulink-linux-client',
            'piulink-apple-app', 'windows', 'windows-sys'
        )
    }

    # Pure-Rust Linux integrated suite lifecycle manager & DEB packager (leaf crate)
    'piulink-linux-suite' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-client-engine',
            'piulink-client-core', 'piulink-wire', 'piulink-tunnel',
            'piulink-windows-player', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-macos-capture', 'piulink-macos-player', 'piulink-linux-player',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'piulink-web-host', 'moonlight-core', 'piulink-stream-core',
            'tokio', 'windows', 'windows-sys'
        )
    }

    # Pure-Rust macOS video/input player binary
    'piulink-macos-player' = @{
        Forbidden = @(
            'piulink-stream-host', 'piulink-host-core', 'piulink-windows-host',
            'piulink-windows-player', 'piulink-windows-client', 'piulink-linux-host',
            'piulink-linux-client', 'piulink-linux-player', 'piulink-linux-suite',
            'piulink-macos-capture', 'piulink-web-host', 'moonlight-core',
            'piulink-stream-core', 'piulink-apple-app', 'windows', 'windows-sys'
        )
    }

    # Minimal HarmonyOS/portable nix compatibility shim (leaf crate)
    'nix' = @{
        Forbidden = @(
            'piulink-stream-rate', 'piulink-client-core', 'piulink-wire',
            'piulink-tunnel', 'piulink-client-engine', 'piulink-stream-host',
            'piulink-host-core', 'piulink-windows-player', 'piulink-macos-capture',
            'piulink-macos-player', 'piulink-linux-player', 'piulink-linux-suite',
            'piulink-web-host', 'piulink-file-transfer', 'moonlight-core',
            'piulink-stream-core', 'piulink-windows-client', 'piulink-windows-host',
            'piulink-linux-host', 'piulink-linux-client', 'piulink-apple-app',
            'piulink-client-app', 'piulink-matte-ui', 'tokio', 'windows', 'windows-sys'
        )
    }
}

$violations = [System.Collections.Generic.List[string]]::new()
$parsedCrates = [ordered]@{}

# 1. Verify all expected manifests exist and parse them
$expectedRelPaths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
foreach ($entry in $expectedManifests.GetEnumerator()) {
    $expectedName = $entry.Key
    $relPath = $entry.Value.Replace('\', '/')
    [void]$expectedRelPaths.Add($relPath)
    $fullPath = [IO.Path]::GetFullPath((Join-Path $RepoRoot $relPath))

    if (!(Test-Path -LiteralPath $fullPath -PathType Leaf)) {
        $violations.Add("Missing expected Cargo manifest: $relPath (expected crate '$expectedName')")
        continue
    }

    $manifest = Parse-CargoManifest -ManifestPath $fullPath
    if ($manifest.Name -ne $expectedName) {
        $violations.Add("Manifest $relPath declares crate '$($manifest.Name)', expected '$expectedName'")
    }
    $parsedCrates[$manifest.Name] = [PSCustomObject]@{
        RelPath  = $relPath
        Manifest = $manifest
    }
}

# 2. Ensure no unregistered Cargo.toml was added under engines/rust/
$enginesRustDir = Join-Path $RepoRoot 'engines/rust'
if (Test-Path -LiteralPath $enginesRustDir -PathType Container) {
    $discovered = Get-ChildItem -LiteralPath $enginesRustDir -Filter 'Cargo.toml' -File -Recurse |
        Where-Object { $_.FullName -notmatch '[/\\]target[/\\]' }
    foreach ($file in $discovered) {
        $rel = [IO.Path]::GetRelativePath($RepoRoot, $file.FullName).Replace('\', '/')
        if (-not $expectedRelPaths.Contains($rel)) {
            $violations.Add("Unregistered Rust crate under engines/rust/: $rel (register it and its layering rules in tools/Check-Architecture.ps1)")
        }
    }
}

# 3. Validate forbidden dependency rules for each registered crate
foreach ($crateEntry in $parsedCrates.GetEnumerator()) {
    $crateName = $crateEntry.Key
    $relPath = $crateEntry.Value.RelPath
    $manifest = $crateEntry.Value.Manifest
    $rule = $layerRules[$crateName]
    if ($null -eq $rule) {
        $violations.Add("No architecture boundary rule defined for crate '$crateName' ($relPath)")
        continue
    }

    $forbiddenSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($f in $rule.Forbidden) {
        [void]$forbiddenSet.Add((Normalize-CrateName $f))
    }

    $scopedForbidden = @{}
    if ($rule.ContainsKey('ScopedForbidden')) {
        foreach ($sf in $rule.ScopedForbidden.GetEnumerator()) {
            $scopedForbidden[(Normalize-CrateName $sf.Key)] = @($sf.Value)
        }
    }

    $seenViolations = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($dep in $manifest.Dependencies) {
        $normDep = Normalize-CrateName $dep.Name
        if ($forbiddenSet.Contains($normDep)) {
            $key = "$crateName|$normDep|$($dep.Scope)"
            if ($seenViolations.Add($key)) {
                $aliasNote = if ($dep.Alias -ne $dep.Name) { " (aliased as '$($dep.Alias)')" } else { '' }
                $violations.Add("$crateName ($relPath) [$($dep.Scope)]: forbidden dependency '$($dep.Name)'$aliasNote")
            }
        } elseif ($scopedForbidden.ContainsKey($normDep)) {
            $allowedScopes = $scopedForbidden[$normDep]
            if ($allowedScopes -notcontains $dep.Scope) {
                $key = "$crateName|$normDep|$($dep.Scope)"
                if ($seenViolations.Add($key)) {
                    $aliasNote = if ($dep.Alias -ne $dep.Name) { " (aliased as '$($dep.Alias)')" } else { '' }
                    $allowedText = $allowedScopes -join ', '
                    $violations.Add("$crateName ($relPath) [$($dep.Scope)]: forbidden dependency '$($dep.Name)'$aliasNote (only permitted in: $allowedText)")
                }
            }
        }
    }
}

# 4. Validate internal crate dependency graph is acyclic (DAG)
$internalNames = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
foreach ($name in $parsedCrates.Keys) { [void]$internalNames.Add((Normalize-CrateName $name)) }

$adj = @{}
foreach ($crateEntry in $parsedCrates.GetEnumerator()) {
    $from = Normalize-CrateName $crateEntry.Key
    $edges = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($dep in $crateEntry.Value.Manifest.Dependencies) {
        $to = Normalize-CrateName $dep.Name
        if ($internalNames.Contains($to) -and $to -ne $from) {
            [void]$edges.Add($to)
        }
    }
    $adj[$from] = @($edges | Sort-Object)
}

# DFS 3-color cycle detection (0 = unvisited, 1 = visiting, 2 = visited)
$color = @{}
$reportedCycles = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
function Visit-Node {
    param([string]$Node, [System.Collections.Generic.List[string]]$Stack)
    $color[$Node] = 1
    $Stack.Add($Node)
    foreach ($next in $adj[$Node]) {
        $state = if ($color.ContainsKey($next)) { $color[$next] } else { 0 }
        if ($state -eq 1) {
            $idx = $Stack.IndexOf($next)
            $cyclePath = ($Stack.GetRange($idx, $Stack.Count - $idx) + @($next)) -join ' -> '
            if ($reportedCycles.Add($cyclePath)) {
                $violations.Add("Cyclic internal crate dependency detected: $cyclePath")
            }
        } elseif ($state -eq 0) {
            Visit-Node -Node $next -Stack $Stack
        }
    }
    $Stack.RemoveAt($Stack.Count - 1)
    $color[$Node] = 2
}

foreach ($node in ($adj.Keys | Sort-Object)) {
    if (-not $color.ContainsKey($node)) {
        Visit-Node -Node $node -Stack ([System.Collections.Generic.List[string]]::new())
    }
}

# 5. Report PASS / FAIL
if ($violations.Count -gt 0) {
    Write-Output "FAIL architecture: $($violations.Count) dependency boundary violation(s) found:"
    foreach ($v in $violations) {
        Write-Output "  - $v"
    }
    throw "Architecture dependency boundary check failed with $($violations.Count) violation(s)."
}

Write-Output "PASS architecture: $($parsedCrates.Count) Rust crates checked (0 dependency boundary violations, 0 cycles)."
