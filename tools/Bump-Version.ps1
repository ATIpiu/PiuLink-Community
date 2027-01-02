[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version,
    [int]$AndroidVersionCode = 0,
    [int]$IosBuildNumber = 0,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))

$parts = $Version.Split('.')
$major = [int]$parts[0]
$minor = [int]$parts[1]
$patch = [int]$parts[2]
if ($AndroidVersionCode -le 0) {
    $AndroidVersionCode = $major * 10000 + $minor * 100 + $patch
}

function Update-FileRegex {
    param(
        [string]$RelPath,
        [string]$Pattern,
        [string]$Replacement,
        [string]$Label,
        [switch]$AllowMultiple
    )
    $full = Join-Path $RepoRoot $RelPath
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        Write-Warning "Missing file: $RelPath"
        return
    }
    $orig = Get-Content -LiteralPath $full -Raw -Encoding UTF8
    $rx = [regex]$Pattern
    $matches = $rx.Matches($orig)
    if ($matches.Count -eq 0 -or (-not $AllowMultiple -and $matches.Count -ne 1)) {
        throw "[$RelPath] Expected $(if ($AllowMultiple) { '>=1' } else { '1' }) match for $Label, got $($matches.Count)"
    }
    $updated = if ($AllowMultiple) { $rx.Replace($orig, $Replacement) } else { $rx.Replace($orig, $Replacement, 1) }
    if ($orig -eq $updated) {
        Write-Host "  = $RelPath ($Label already up to date)" -ForegroundColor DarkGray
        return
    }
    if ($DryRun) {
        Write-Host "  ~ [DryRun] $RelPath ($Label -> $Version)" -ForegroundColor Yellow
        return
    }
    [IO.File]::WriteAllText($full, $updated, [Text.UTF8Encoding]::new($false))
    Write-Host "  + $RelPath ($Label -> $Version)" -ForegroundColor Green
}

Write-Host "=== Bumping PiuLink version to $Version (android versionCode=$AndroidVersionCode) ===" -ForegroundColor Cyan

# Windows Host & Client
Update-FileRegex 'crates/piulink-host-core/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'host-core version'
Update-FileRegex 'apps/windows-host/rust-host/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'windows-host version'
Update-FileRegex 'apps/windows-client/rust-client/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'windows-client version'
Update-FileRegex 'apps/windows-client/rust-client/installer-version.txt' '\A\s*\d+\.\d+\.\d+\s*\z' "$Version`n" 'windows-client installer-version'
Update-FileRegex 'apps/windows-host/installers/PiuLink.Host.Setup/PiuLink.Host.Setup.wixproj' '(<PiuLinkRustHostVersion[^>]*>)[^<]+(</PiuLinkRustHostVersion>)' "`${1}$Version`${2}" 'wixproj host version'

# Linux Suite
Update-FileRegex 'apps/linux-suite/VERSION' '\A\s*\d+\.\d+\.\d+\s*\z' "$Version`n" 'linux-suite VERSION'
Update-FileRegex 'apps/linux-host/rust-host/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'linux-host version'
Update-FileRegex 'apps/linux-client/rust-client/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'linux-client version'
Update-FileRegex 'apps/linux-suite/rust-suite/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'linux-suite version'
Update-FileRegex 'apps/linux-suite/rust-suite/Cargo.lock' '(?s)(name\s*=\s*"piulink-linux-suite"\r?\nversion\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'linux-suite Cargo.lock version'

# macOS
Update-FileRegex 'apps/macos-client/VERSION' '\A\s*\d+\.\d+\.\d+\s*\z' "$Version`n" 'macos VERSION'
Update-FileRegex 'engines/rust/apple-app/Cargo.toml' '(?m)(^version\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'apple-app version'
Update-FileRegex 'engines/rust/integration/portable/Cargo.lock' '(?s)(name\s*=\s*"piulink-apple-app"\r?\nversion\s*=\s*")[^"]+(")' "`${1}$Version`${2}" 'portable Cargo.lock apple-app version'

# The workspace lock pins each local package independently of its manifest.
foreach ($crate in @('piulink-host-core','piulink-windows-host','piulink-windows-client',
                      'piulink-linux-host','piulink-linux-client','piulink-apple-app')) {
    $pattern = '(?m)(^name\s*=\s*"' + [regex]::Escape($crate) + '"\r?\nversion\s*=\s*")[^"]+(")'
    Update-FileRegex 'Cargo.lock' $pattern ('${1}' + $Version + '${2}') "$crate workspace lock"
}

# Android
Update-FileRegex 'piulink-android/app/build.gradle' '(versionName\s+")[^"]+(")' "`${1}$Version`${2}" 'android versionName'
Update-FileRegex 'piulink-android/app/build.gradle' '(versionCode\s*=\s*)\d+' "`${1}$AndroidVersionCode" 'android versionCode'

# iOS
Update-FileRegex 'apps/ios-client/prepare.py' '(marketing_version\s*=\s*")\d+\.\d+\.\d+(")' "`${1}$Version`${2}" 'ios marketing_version'

# HarmonyOS
Update-FileRegex 'apps/harmony-client/piulink.patch' '(\+\s+"versionName":\s*")[^"]+(")' "`${1}$Version`${2}" 'harmony versionName'
Update-FileRegex 'apps/harmony-client/piulink.patch' '(\+\s+"versionCode":\s*)\d+' "`${1}$AndroidVersionCode" 'harmony versionCode'

# User Guide README version baseline & platform rows
Update-FileRegex 'docs/user-guide/README.md' '(源码（`v)\d+\.\d+\.\d+(`；其中 Windows / macOS / Linux / Android / iOS 公开包为 `)\d+\.\d+\.\d+(`)' "`${1}$Version`${2}$Version`${3}" 'user-guide baseline version'
Update-FileRegex 'docs/user-guide/README.md' '(?m)^(\|\s*\*\*(?:Windows|macOS|Linux|Android|iOS / iPadOS)\*\*[^|]*\|\s*`)\d+\.\d+\.\d+(`)' "`${1}$Version`${2}" 'user-guide platform version' -AllowMultiple
Update-FileRegex 'docs/user-guide/README.md' '(（源码 `)\d+\.\d+\.\d+(`）)' "`${1}$Version`${2}" 'user-guide source version' -AllowMultiple

Write-Host "=== Done ===" -ForegroundColor Cyan
