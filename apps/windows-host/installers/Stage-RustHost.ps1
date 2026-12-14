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

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\..')).Path

if (-not $OutputDir) {
    $OutputDir = Join-Path $PSScriptRoot 'staging\PiuLink.Host.Rust'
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

$hostBinaryMap = @(
    [ordered]@{ Source = 'piulink-host-app.exe';       Staged = 'PiuLink.Host.exe';           Role = 'host-app' }
    [ordered]@{ Source = 'piulink-host.exe';           Staged = 'piulink-host.exe';           Role = 'host-cli' }
    [ordered]@{ Source = 'piulink-share-target.exe';   Staged = 'PiuLink.ShareTarget.exe';    Role = 'share-target' }
    [ordered]@{ Source = 'piulink-restore-bundle.exe'; Staged = 'piulink-restore-bundle.exe'; Role = 'restore-bundle' }
    [ordered]@{ Source = 'piulink-stream-host.exe';    Staged = 'piulink-stream-host.exe';    Role = 'stream-host' }
    [ordered]@{ Source = 'piulink-stream-service.exe'; Staged = 'piulink-stream-service.exe'; Role = 'stream-service' }
    [ordered]@{ Source = 'piulink-dxgi-sdr.exe';       Staged = 'piulink-dxgi-sdr.exe';       Role = 'dxgi-sdr' }
    [ordered]@{ Source = 'piulink-web-host.exe';       Staged = 'piulink-web-host.exe';       Role = 'web-host' }
    [ordered]@{ Source = 'piulink-direct.exe';         Staged = 'piulink-direct.exe';         Role = 'direct-tunnel' }
)

function Get-NormalizedRelativePath {
    param([Parameter(Mandatory)][string]$BaseDir, [Parameter(Mandatory)][string]$TargetPath)
    $baseFull = [System.IO.Path]::GetFullPath($BaseDir).TrimEnd('\', '/')
    $targetFull = [System.IO.Path]::GetFullPath($TargetPath)
    if ($targetFull.StartsWith($baseFull + '\', [System.StringComparison]::OrdinalIgnoreCase) -or
        $targetFull.StartsWith($baseFull + '/', [System.StringComparison]::OrdinalIgnoreCase)) {
        return $targetFull.Substring($baseFull.Length + 1).Replace('\', '/')
    }
    return $targetFull.Replace('\', '/')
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
                $rel = Get-NormalizedRelativePath -BaseDir $RootPath -TargetPath $file.FullName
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

if (-not $SkipBuild) {
    $cargoArgs = @('build', '-p', 'piulink-windows-host', '-p', 'piulink-stream-host', '-p', 'piulink-web-host')
    $directCargoArgs = @('build', '-p', 'piulink-tunnel', '--bin', 'piulink-direct')
    if ($Profile -eq 'release') {
        $cargoArgs += '--release'
        $directCargoArgs += '--release'
    }
    Write-Host "Building pure-Rust Windows Host packages ($Profile): cargo $($cargoArgs -join ' ')"
    Push-Location -LiteralPath $repoRoot
    try {
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE."
        }
        Write-Host "Building piulink-direct sidecar ($Profile): cargo $($directCargoArgs -join ' ')"
        & cargo @directCargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build piulink-direct failed with exit code $LASTEXITCODE."
        }
    } finally {
        Pop-Location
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
        throw "Required pure-Rust host binary not found: $srcPath (run without -SkipBuild to compile)."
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

# Stage VCRUNTIME140.dll beside Rust host binaries so clean Windows installs do not require VC++ Redistributable.
$vcRuntimeCandidates = @(
    (Join-Path $profileDir 'VCRUNTIME140.dll'),
    (Join-Path $env:SystemRoot 'System32\VCRUNTIME140.dll')
)
$vcRuntimeSource = $vcRuntimeCandidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
if (-not $vcRuntimeSource) {
    throw "Required VC++ runtime VCRUNTIME140.dll not found in '$profileDir' or System32."
}
$vcRuntimeDest = Join-Path $OutputDir 'VCRUNTIME140.dll'
Copy-Item -LiteralPath $vcRuntimeSource -Destination $vcRuntimeDest -Force
$vcRuntimeItem = Get-Item -LiteralPath $vcRuntimeDest
$vcRuntimeHash = (Get-FileHash -LiteralPath $vcRuntimeDest -Algorithm SHA256).Hash.ToLowerInvariant()
$allFiles.Add([ordered]@{
    relativePath = 'VCRUNTIME140.dll'
    sizeBytes    = [int64]$vcRuntimeItem.Length
    sha256       = $vcRuntimeHash
})

# Also stage VCRUNTIME140.dll into engine/ so Test-HostInstaller.ps1 and engine binaries find it.
$engineDir = Join-Path $OutputDir 'engine'
if (-not (Test-Path -LiteralPath $engineDir -PathType Container)) {
    $null = New-Item -ItemType Directory -Path $engineDir -Force
}
$engineVcRuntimeDest = Join-Path $engineDir 'VCRUNTIME140.dll'
Copy-Item -LiteralPath $vcRuntimeSource -Destination $engineVcRuntimeDest -Force
$allFiles.Add([ordered]@{
    relativePath = 'engine/VCRUNTIME140.dll'
    sizeBytes    = [int64]$vcRuntimeItem.Length
    sha256       = $vcRuntimeHash
})

# Stage signed drivers if present
$driverSpecs = @(
    @{ Kind = 'microphone'; Path = $(if ($MicrophoneDriverDir) { $MicrophoneDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkMic-signed-x64' }) }
    @{ Kind = 'display';    Path = $(if ($VirtualDisplayDriverDir) { $VirtualDisplayDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkDisplay-signed-x64' }) }
    @{ Kind = 'speaker';    Path = $(if ($SpeakerDriverDir) { $SpeakerDriverDir } else { Join-Path $repoRoot 'artifacts\PiuLinkSpeaker-signed-x64' }) }
)

$stagedDrivers = [System.Collections.Generic.List[object]]::new()
foreach ($spec in $driverSpecs) {
    if (-not $spec.Path -or -not (Test-Path -LiteralPath $spec.Path -PathType Container)) {
        continue
    }
    $driverDestRoot = Join-Path $OutputDir (Join-Path 'drivers' $spec.Kind)
    $null = New-Item -ItemType Directory -Path $driverDestRoot -Force
    $driverFiles = [System.Collections.Generic.List[System.IO.FileInfo]]::new()
    foreach ($f in (Get-ChildItem -LiteralPath $spec.Path -File -Recurse)) { $driverFiles.Add($f) }
    if ($spec.Kind -eq 'display') {
        $mitNotice = Join-Path $repoRoot 'apps\windows-host\display-driver\Virtual-Display-Driver-MIT.txt'
        if ((Test-Path -LiteralPath $mitNotice -PathType Leaf) -and -not ($driverFiles | Where-Object { $_.Name -eq 'Virtual-Display-Driver-MIT.txt' })) {
            $driverFiles.Add((Get-Item -LiteralPath $mitNotice))
        }
    }
    foreach ($file in $driverFiles) {
        if ($file.FullName.StartsWith($spec.Path, [StringComparison]::OrdinalIgnoreCase)) {
            $relFromDriver = (Get-NormalizedRelativePath -BaseDir $spec.Path -TargetPath $file.FullName).Replace('/', '\')
        } else {
            $relFromDriver = $file.Name
        }
        $dstFile = Join-Path $driverDestRoot $relFromDriver
        $dstParent = Split-Path -Path $dstFile -Parent
        if (-not (Test-Path -LiteralPath $dstParent -PathType Container)) {
            $null = New-Item -ItemType Directory -Path $dstParent -Force
        }
        Copy-Item -LiteralPath $file.FullName -Destination $dstFile -Force

        $relFromRoot = Get-NormalizedRelativePath -BaseDir $OutputDir -TargetPath $dstFile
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

$manifestPath = Join-Path $OutputDir 'manifest.json'
$manifestObj = [ordered]@{
    schemaVersion         = 1
    product               = 'PiuLink.Host.Rust'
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

Write-Host "Staged pure-Rust Windows Host ($Profile) to $OutputDir ($($stagedBinaries.Count) binaries, $($stagedDrivers.Count) driver files, 0 .NET DLLs)."
return [pscustomobject]@{
    OutputDir    = $OutputDir
    ManifestPath = $manifestPath
    Profile      = $Profile
    Binaries     = @($stagedBinaries)
    Drivers      = @($stagedDrivers)
}
