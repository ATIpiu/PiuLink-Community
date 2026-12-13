[CmdletBinding()]
param(
    [ValidateSet('debug', 'release')]
    [string]$Profile = 'release',
    [string]$OutputDir,
    [string]$TargetDir,
    [switch]$SkipBuild,
    [string]$MicrophoneDriverDir,
    [string]$VirtualDisplayDriverDir,
    [string]$SpeakerDriverDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path

if (-not $OutputDir) {
    $OutputDir = Join-Path $repoRoot "artifacts\PiuLink-Windows-Rust-Suite-$Profile"
}
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)

if (-not $TargetDir) {
    if ($env:CARGO_TARGET_DIR) {
        $TargetDir = $env:CARGO_TARGET_DIR
    } else {
        $TargetDir = Join-Path $repoRoot 'target'
    }
}
$TargetDir = [System.IO.Path]::GetFullPath($TargetDir)

$rootCargoToml         = Join-Path $repoRoot 'Cargo.toml'
$rustHostManifest      = Join-Path $repoRoot 'apps\windows-host\rust-host\Cargo.toml'
$restoreBundleManifest = Join-Path $repoRoot 'apps\windows-host\restore-bundle\Cargo.toml'
$streamHostManifest    = Join-Path $repoRoot 'engines\rust\host\Cargo.toml'
$webHostManifest       = Join-Path $repoRoot 'engines\rust\web-session\Cargo.toml'
$windowsClientManifest = Join-Path $repoRoot 'apps\windows-client\rust-client\Cargo.toml'
$windowsPlayerManifest = Join-Path $repoRoot 'engines\rust\integration\windows-player\Cargo.toml'

$clientBinaryMap = @(
    [ordered]@{ Source = 'piulink-windows-client.exe'; Staged = 'PiuLink.Client.Rust.exe'; Role = 'client-app' }
    [ordered]@{ Source = 'piulink.exe';                Staged = 'piulink.exe';             Role = 'client-cli' }
    [ordered]@{ Source = 'piulink-stream-rust.exe';    Staged = 'PiuLink-Stream-Rust.exe'; Role = 'stream-player' }
)

function Invoke-CargoBuildManifest {
    param(
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][string]$CargoProfile,
        [Parameter(Mandatory)][string]$CargoTargetDir
    )

    if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
        throw "Required Cargo manifest not found: $ManifestPath"
    }

    $cargoArgs = @('build', '--manifest-path', $ManifestPath, '--target-dir', $CargoTargetDir)
    if ($CargoProfile -eq 'release') {
        $cargoArgs += '--release'
    }
    Write-Host "Building crate ($CargoProfile): cargo $($cargoArgs -join ' ')"
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed for '$ManifestPath' with exit code $LASTEXITCODE."
    }
}

function Assert-ZeroDotNetRuntime {
    param([Parameter(Mandatory)][string]$RootPath)

    $forbiddenPatterns = @(
        '^hostfxr\.dll$',
        '^hostpolicy\.dll$',
        '^coreclr\.dll$',
        '^clrjit\.dll$',
        '^mscordaccore\.dll$',
        '^mscordbi\.dll$',
        '^mscorrc\.dll$',
        '^System\..*\.dll$',
        '^Microsoft\..*\.dll$',
        '^WindowsBase\.dll$',
        '^PresentationCore\.dll$',
        '^PresentationFramework\.dll$',
        '\.runtimeconfig\.json$',
        '\.deps\.json$'
    )

    $violations = [System.Collections.Generic.List[string]]::new()
    foreach ($file in (Get-ChildItem -LiteralPath $RootPath -File -Recurse)) {
        foreach ($pattern in $forbiddenPatterns) {
            if ($file.Name -match $pattern) {
                $rel = [System.IO.Path]::GetRelativePath($RootPath, $file.FullName).Replace('\', '/')
                $violations.Add($rel)
                break
            }
        }
    }

    if ($violations.Count -gt 0) {
        throw "Zero-.NET assertion failed! Forbidden .NET runtime artifacts found in '$RootPath': $($violations -join ', ')"
    }
}

function Verify-SuiteManifest {
    param(
        [Parameter(Mandatory)][string]$RootPath,
        [Parameter(Mandatory)][string]$ManifestPath
    )

    if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
        throw "Suite manifest not found: $ManifestPath"
    }
    $manifest = Get-Content -LiteralPath $ManifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ([int]$manifest.dotnetRuntimeDllCount -ne 0) {
        throw "Suite manifest reports non-zero .NET runtime DLL count: $($manifest.dotnetRuntimeDllCount)"
    }

    $verifiedCount = 0
    foreach ($entry in $manifest.files) {
        $fullPath = Join-Path $RootPath ($entry.relativePath -replace '/', '\')
        if (-not (Test-Path -LiteralPath $fullPath -PathType Leaf)) {
            throw "Manifest verification failed: missing file '$($entry.relativePath)'."
        }
        $item = Get-Item -LiteralPath $fullPath
        if ($item.Length -ne [int64]$entry.sizeBytes) {
            throw "Manifest verification failed: size mismatch for '$($entry.relativePath)' (expected $($entry.sizeBytes), actual $($item.Length))."
        }
        $actualHash = (Get-FileHash -LiteralPath $fullPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $entry.sha256.ToLowerInvariant()) {
            throw "Manifest verification failed: SHA-256 mismatch for '$($entry.relativePath)' (expected $($entry.sha256), actual $actualHash)."
        }
        $verifiedCount++
    }
    return $verifiedCount
}

$hasRustHost = Test-Path -LiteralPath $rustHostManifest -PathType Leaf
$hasRestoreBundle = Test-Path -LiteralPath $restoreBundleManifest -PathType Leaf

if (-not $SkipBuild) {
    if (-not $hasRustHost) {
        $guidance = @(
            "Pure-Rust Windows Host crate is not present at '$rustHostManifest' yet."
            "Full pure-Rust Windows Suite staging requires 'apps/windows-host/rust-host' (scheduled for a later stage)."
            "Available now in this branch:"
            "  1. Standalone pure-Rust restore-bundle staging: pwsh ./apps/windows-host/installers/Stage-RustHost.ps1 -RestoreBundleOnly"
            "  2. Stage prebuilt Rust Suite binaries from another target dir: pwsh ./apps/windows-suite/Build-RustSuite.ps1 -SkipBuild -TargetDir <path>"
            "  3. Production Windows Suite build: pwsh ./apps/windows-suite/Build-WindowsSuite.ps1"
        ) -join [Environment]::NewLine
        throw $guidance
    }

    $useRootWorkspace = $false
    if (Test-Path -LiteralPath $rootCargoToml -PathType Leaf) {
        $rootCargoText = Get-Content -LiteralPath $rootCargoToml -Raw -Encoding UTF8
        if ($rootCargoText -match 'apps/windows-host/rust-host' -and $rootCargoText -match 'apps/windows-client/rust-client') {
            $useRootWorkspace = $true
        }
    }

    if ($useRootWorkspace) {
        $cargoArgs = @(
            'build',
            '--target-dir', $TargetDir,
            '-p', 'piulink-windows-host',
            '-p', 'piulink-stream-host',
            '-p', 'piulink-web-host',
            '-p', 'piulink-windows-client',
            '-p', 'piulink-windows-player'
        )
        if ($Profile -eq 'release') {
            $cargoArgs += '--release'
        }
        Write-Host "Building pure-Rust Windows Suite workspace packages ($Profile): cargo $($cargoArgs -join ' ')"
        Push-Location -LiteralPath $repoRoot
        try {
            & cargo @cargoArgs
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build failed with exit code $LASTEXITCODE."
            }
        } finally {
            Pop-Location
        }
        if ($hasRestoreBundle) {
            Invoke-CargoBuildManifest -ManifestPath $restoreBundleManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        }
    } else {
        Invoke-CargoBuildManifest -ManifestPath $rustHostManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        if ($hasRestoreBundle) {
            Invoke-CargoBuildManifest -ManifestPath $restoreBundleManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        }
        Invoke-CargoBuildManifest -ManifestPath $streamHostManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        Invoke-CargoBuildManifest -ManifestPath $webHostManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        Invoke-CargoBuildManifest -ManifestPath $windowsClientManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
        Invoke-CargoBuildManifest -ManifestPath $windowsPlayerManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
    }
}

$stageHostScript = Join-Path $repoRoot 'apps\windows-host\installers\Stage-RustHost.ps1'
if (-not (Test-Path -LiteralPath $stageHostScript -PathType Leaf)) {
    throw "Host staging script not found: $stageHostScript"
}

$hostStageArgs = @{
    Profile   = $Profile
    OutputDir = $OutputDir
    TargetDir = $TargetDir
    SkipBuild = $true
}
if ($MicrophoneDriverDir)     { $hostStageArgs.MicrophoneDriverDir     = $MicrophoneDriverDir }
if ($VirtualDisplayDriverDir) { $hostStageArgs.VirtualDisplayDriverDir = $VirtualDisplayDriverDir }
if ($SpeakerDriverDir)        { $hostStageArgs.SpeakerDriverDir        = $SpeakerDriverDir }

$hostResult = & $stageHostScript @hostStageArgs

$profileDir = Join-Path $TargetDir $Profile
$allBinaries = [System.Collections.Generic.List[object]]::new()
foreach ($b in $hostResult.Binaries) {
    $allBinaries.Add($b)
}

foreach ($entry in $clientBinaryMap) {
    $srcPath = Join-Path $profileDir $entry.Source
    if (-not (Test-Path -LiteralPath $srcPath -PathType Leaf)) {
        throw "Required pure-Rust client binary not found: $srcPath (run without -SkipBuild to compile)."
    }
    $dstPath = Join-Path $OutputDir $entry.Staged
    Copy-Item -LiteralPath $srcPath -Destination $dstPath -Force

    $item = Get-Item -LiteralPath $dstPath
    $hash = (Get-FileHash -LiteralPath $dstPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $allBinaries.Add([ordered]@{
        source       = $entry.Source
        staged       = $entry.Staged
        role         = $entry.Role
        component    = 'client'
        relativePath = $entry.Staged
        sizeBytes    = [int64]$item.Length
        sha256       = $hash
    })
}

Assert-ZeroDotNetRuntime -RootPath $OutputDir

$allFiles = [System.Collections.Generic.List[object]]::new()
foreach ($b in $allBinaries) {
    $allFiles.Add([ordered]@{
        relativePath = $b.relativePath
        sizeBytes    = [int64]$b.sizeBytes
        sha256       = $b.sha256
    })
}
foreach ($d in $hostResult.Drivers) {
    $allFiles.Add([ordered]@{
        relativePath = $d.relativePath
        sizeBytes    = [int64]$d.sizeBytes
        sha256       = $d.sha256
    })
}

$manifestPath = Join-Path $OutputDir 'manifest.json'
$manifestObj = [ordered]@{
    schemaVersion         = 1
    product               = 'PiuLink.Windows.Suite.Rust'
    runtime               = 'pure-rust'
    profile               = $Profile
    dotnetRuntimeDllCount = 0
    generatedAtUtc        = [DateTime]::UtcNow.ToString('o')
    binaries              = @($allBinaries)
    drivers               = @($hostResult.Drivers)
    files                 = @($allFiles)
}
$manifestObj | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $manifestPath -Encoding UTF8

$verifiedCount = Verify-SuiteManifest -RootPath $OutputDir -ManifestPath $manifestPath

Write-Host ''
Write-Host "Pure-Rust Windows Suite staged successfully ($Profile): $OutputDir"
Write-Host "Verified $verifiedCount file(s) against manifest.json SHA-256 hashes; 0 .NET runtime DLLs."
$allBinaries | ForEach-Object {
    [pscustomobject]@{
        Component = $_.component
        Staged    = $_.staged
        Source    = $_.source
        SizeBytes = $_.sizeBytes
        Sha256    = $_.sha256.Substring(0, 16) + '...'
    }
} | Format-Table -AutoSize | Out-String | Write-Host

return [pscustomobject]@{
    OutputDir             = $OutputDir
    ManifestPath          = $manifestPath
    Profile               = $Profile
    VerifiedFileCount     = $verifiedCount
    DotNetRuntimeDllCount = 0
    Binaries              = @($allBinaries)
    Drivers               = @($hostResult.Drivers)
}
