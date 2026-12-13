[CmdletBinding()]
param(
    [ValidateSet('debug', 'release')]
    [string]$Profile = 'release',
    [string]$OutputDir,
    [string]$TargetDir,
    [switch]$SkipBuild,
    [switch]$RestoreBundleOnly,
    [string]$MicrophoneDriverDir,
    [string]$VirtualDisplayDriverDir,
    [string]$SpeakerDriverDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\..')).Path

if (-not $OutputDir) {
    $defaultStageName = if ($RestoreBundleOnly) { 'PiuLink.RestoreBundle.Rust' } else { 'PiuLink.Host.Rust' }
    $OutputDir = Join-Path $PSScriptRoot (Join-Path 'staging' $defaultStageName)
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

$restoreBundleEntry = [ordered]@{
    Source = 'piulink-restore-bundle.exe'
    Staged = 'piulink-restore-bundle.exe'
    Role   = 'restore-bundle'
}

$fullHostBinaryMap = @(
    [ordered]@{ Source = 'piulink-host-app.exe';       Staged = 'PiuLink.Host.exe';           Role = 'host-app' }
    [ordered]@{ Source = 'piulink-host.exe';           Staged = 'piulink-host.exe';           Role = 'host-cli' }
    [ordered]@{ Source = 'piulink-share-target.exe';   Staged = 'PiuLink.ShareTarget.exe';    Role = 'share-target' }
    $restoreBundleEntry
    [ordered]@{ Source = 'piulink-stream-host.exe';    Staged = 'piulink-stream-host.exe';    Role = 'stream-host' }
    [ordered]@{ Source = 'piulink-stream-service.exe'; Staged = 'piulink-stream-service.exe'; Role = 'stream-service' }
    [ordered]@{ Source = 'piulink-dxgi-sdr.exe';       Staged = 'piulink-dxgi-sdr.exe';       Role = 'dxgi-sdr' }
    [ordered]@{ Source = 'piulink-web-host.exe';       Staged = 'piulink-web-host.exe';       Role = 'web-host' }
)

$hostBinaryMap = if ($RestoreBundleOnly) {
    @($restoreBundleEntry)
} else {
    $fullHostBinaryMap
}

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

function Verify-StageManifest {
    param(
        [Parameter(Mandatory)][string]$RootPath,
        [Parameter(Mandatory)][string]$ManifestPath
    )

    if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
        throw "Manifest not found: $ManifestPath"
    }
    $manifest = Get-Content -LiteralPath $ManifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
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
    }
}

$hasRustHost = Test-Path -LiteralPath $rustHostManifest -PathType Leaf
$hasRestoreBundle = Test-Path -LiteralPath $restoreBundleManifest -PathType Leaf

if ($RestoreBundleOnly) {
    if (-not $SkipBuild) {
        if (-not $hasRestoreBundle) {
            throw "Standalone restore-bundle crate not found at '$restoreBundleManifest'."
        }
        Invoke-CargoBuildManifest -ManifestPath $restoreBundleManifest -CargoProfile $Profile -CargoTargetDir $TargetDir
    }
} else {
    if (-not $SkipBuild) {
        if (-not $hasRustHost) {
            $guidance = @(
                "Pure-Rust Windows Host crate is not present at '$rustHostManifest' yet."
                "This branch currently ships the standalone pure-Rust 'apps/windows-host/restore-bundle' crate alongside the production C# Windows Host."
                "Options:"
                "  1. Build and stage the standalone pure-Rust restore-bundle now: pwsh ./apps/windows-host/installers/Stage-RustHost.ps1 -RestoreBundleOnly"
                "  2. Stage prebuilt pure-Rust host binaries from another target dir: pwsh ./apps/windows-host/installers/Stage-RustHost.ps1 -SkipBuild -TargetDir <path>"
                "  3. Build the production Windows Host installer: dotnet build apps/windows-host/installers/PiuLink.Host.Setup.wixproj"
            ) -join [Environment]::NewLine
            throw $guidance
        }

        $useRootWorkspace = $false
        if (Test-Path -LiteralPath $rootCargoToml -PathType Leaf) {
            $rootCargoText = Get-Content -LiteralPath $rootCargoToml -Raw -Encoding UTF8
            if ($rootCargoText -match 'apps/windows-host/rust-host') {
                $useRootWorkspace = $true
            }
        }

        if ($useRootWorkspace) {
            $cargoArgs = @('build', '--target-dir', $TargetDir, '-p', 'piulink-windows-host', '-p', 'piulink-stream-host', '-p', 'piulink-web-host')
            if ($Profile -eq 'release') {
                $cargoArgs += '--release'
            }
            Write-Host "Building pure-Rust Windows Host workspace packages ($Profile): cargo $($cargoArgs -join ' ')"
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
        }
    }
}

$profileDir = Join-Path $TargetDir $Profile
if (-not (Test-Path -LiteralPath $profileDir -PathType Container)) {
    throw "Cargo profile directory not found: $profileDir"
}

if (Test-Path -LiteralPath $OutputDir) {
    Remove-Item -LiteralPath $OutputDir -Recurse -Force
}
$null = New-Item -ItemType Directory -Path $OutputDir -Force

$stagedBinaries = [System.Collections.Generic.List[object]]::new()
$allFiles = [System.Collections.Generic.List[object]]::new()

foreach ($entry in $hostBinaryMap) {
    $srcPath = Join-Path $profileDir $entry.Source
    if (-not (Test-Path -LiteralPath $srcPath -PathType Leaf)) {
        $hint = if (-not $hasRustHost -and -not $RestoreBundleOnly) {
            " (Note: 'apps/windows-host/rust-host' is not present in this branch yet; pass -RestoreBundleOnly to stage only piulink-restore-bundle.exe.)"
        } else {
            " (run without -SkipBuild to compile)."
        }
        throw "Required pure-Rust host binary not found: $srcPath$hint"
    }
    $dstPath = Join-Path $OutputDir $entry.Staged
    Copy-Item -LiteralPath $srcPath -Destination $dstPath -Force

    $item = Get-Item -LiteralPath $dstPath
    $hash = (Get-FileHash -LiteralPath $dstPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $record = [ordered]@{
        source       = $entry.Source
        staged       = $entry.Staged
        role         = $entry.Role
        component    = 'host'
        relativePath = $entry.Staged
        sizeBytes    = [int64]$item.Length
        sha256       = $hash
    }
    $stagedBinaries.Add($record)
    $allFiles.Add([ordered]@{
        relativePath = $entry.Staged
        sizeBytes    = [int64]$item.Length
        sha256       = $hash
    })
}

# Stage signed drivers if present (skipped in -RestoreBundleOnly mode unless explicitly passed)
$driverSpecs = @()
if (-not $RestoreBundleOnly) {
    $driverSpecs = @(
        @{ Kind = 'microphone'; Path = $(if ($MicrophoneDriverDir) { $MicrophoneDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkMic-signed-x64' }) }
        @{ Kind = 'display';    Path = $(if ($VirtualDisplayDriverDir) { $VirtualDisplayDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkDisplay-signed-x64' }) }
        @{ Kind = 'speaker';    Path = $(if ($SpeakerDriverDir) { $SpeakerDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkSpeaker-signed-x64' }) }
    )
} else {
    if ($MicrophoneDriverDir)     { $driverSpecs += @{ Kind = 'microphone'; Path = $MicrophoneDriverDir } }
    if ($VirtualDisplayDriverDir) { $driverSpecs += @{ Kind = 'display';    Path = $VirtualDisplayDriverDir } }
    if ($SpeakerDriverDir)        { $driverSpecs += @{ Kind = 'speaker';    Path = $SpeakerDriverDir } }
}

$stagedDrivers = [System.Collections.Generic.List[object]]::new()
foreach ($spec in $driverSpecs) {
    if (-not $spec.Path -or -not (Test-Path -LiteralPath $spec.Path -PathType Container)) {
        continue
    }
    $driverDestRoot = Join-Path $OutputDir (Join-Path 'drivers' $spec.Kind)
    $null = New-Item -ItemType Directory -Path $driverDestRoot -Force
    foreach ($file in (Get-ChildItem -LiteralPath $spec.Path -File -Recurse)) {
        $relFromDriver = [System.IO.Path]::GetRelativePath($spec.Path, $file.FullName)
        $dstFile = Join-Path $driverDestRoot $relFromDriver
        $dstParent = Split-Path -Path $dstFile -Parent
        if (-not (Test-Path -LiteralPath $dstParent -PathType Container)) {
            $null = New-Item -ItemType Directory -Path $dstParent -Force
        }
        Copy-Item -LiteralPath $file.FullName -Destination $dstFile -Force

        $relFromRoot = [System.IO.Path]::GetRelativePath($OutputDir, $dstFile).Replace('\', '/')
        $hash = (Get-FileHash -LiteralPath $dstFile -Algorithm SHA256).Hash.ToLowerInvariant()
        $item = Get-Item -LiteralPath $dstFile
        $stagedDrivers.Add([ordered]@{
            kind         = $spec.Kind
            relativePath = $relFromRoot
            sizeBytes    = [int64]$item.Length
            sha256       = $hash
        })
        $allFiles.Add([ordered]@{
            relativePath = $relFromRoot
            sizeBytes    = [int64]$item.Length
            sha256       = $hash
        })
    }
}

Assert-ZeroDotNetRuntime -RootPath $OutputDir

$productName = if ($RestoreBundleOnly) { 'PiuLink.RestoreBundle.Rust' } else { 'PiuLink.Host.Rust' }
$manifestPath = Join-Path $OutputDir 'manifest.json'
$manifestObj = [ordered]@{
    schemaVersion         = 1
    product               = $productName
    runtime               = 'pure-rust'
    profile               = $Profile
    dotnetRuntimeDllCount = 0
    generatedAtUtc        = [DateTime]::UtcNow.ToString('o')
    binaries              = @($stagedBinaries)
    drivers               = @($stagedDrivers)
    files                 = @($allFiles)
}
$manifestObj | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $manifestPath -Encoding UTF8

Verify-StageManifest -RootPath $OutputDir -ManifestPath $manifestPath

Write-Host "Staged $productName ($Profile) to $OutputDir ($($stagedBinaries.Count) binaries, $($stagedDrivers.Count) driver files, 0 .NET DLLs)."
return [pscustomobject]@{
    OutputDir    = $OutputDir
    ManifestPath = $manifestPath
    Profile      = $Profile
    Binaries     = @($stagedBinaries)
    Drivers      = @($stagedDrivers)
}
