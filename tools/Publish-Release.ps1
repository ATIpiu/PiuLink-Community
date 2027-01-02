[CmdletBinding()]
param(
    [switch]$Windows,
    [switch]$Android,
    [switch]$Linux,
    [switch]$All,
    [switch]$BumpVersion,
    [switch]$AllowOverwrite,
    [switch]$RunAndroidLint,
    [switch]$NoWaitCi,
    [switch]$SyncKnowledge,
    [switch]$SkipBuild,
    [switch]$SkipGitHub,
    [switch]$SkipSite,
    [switch]$SkipVps,
    [switch]$SkipQuark,
    [switch]$SkipPush,
    [switch]$DryRun,
    [string]$RustEngineDir,
    [string]$PrebuiltShareDir,
    [ValidateSet('0', '1')]
    [string]$PiuLinkPureRust = '1',
    [string]$AndroidSigningDir,
    [string]$LinuxBuildHost = 'atipiu-home-lan',
    [string]$LinuxRemoteDir = '~/piulink-linux-pure-rust',
    [string]$LinuxMaxGlibc = '2.35',
    [string]$OutputDir,
    [string]$VpsHost = 'atipiu-vps',
    [string]$QuarkCli,
    [string]$QuarkArchiveScript,
    [string]$NotesFile
)

$ErrorActionPreference = 'Stop'

if ($All) {
    $Windows = $true
    $Android = $true
    $Linux = $true
} elseif (-not $Windows -and -not $Android -and -not $Linux) {
    $Windows = $true
    $Android = $true
}

$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$ParentWork = [IO.Path]::GetFullPath((Join-Path $RepoRoot '..'))

function Write-Phase([string]$Message) {
    Write-Host "`n=== $Message ===" -ForegroundColor Cyan
}

function Initialize-ToolchainEnvironment {
    $cleanedEntries = @()
    foreach ($entry in (($env:PATH -replace '"', '') -split ';')) {
        $trimmed = $entry.Trim()
        if ($trimmed -and $trimmed -notmatch '\\Microsoft\\WindowsApps\\?$') {
            $cleanedEntries += $trimmed
        }
    }

    $candidates = @(
        (Join-Path $env:USERPROFILE '.cargo\bin'),
        'C:\Program Files\PowerShell\7',
        (Join-Path $env:USERPROFILE '.hub\runtimes\python'),
        (Join-Path $env:USERPROFILE 'miniforge3'),
        (Join-Path $env:USERPROFILE 'miniconda3')
    )
    if (-not (Get-Command cmake.exe -CommandType Application -ErrorAction SilentlyContinue) -and $env:LOCALAPPDATA) {
        $wingetCmake = Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages\Kitware.CMake*\*\bin\cmake.exe') -File -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($wingetCmake) {
            $candidates += $wingetCmake.DirectoryName
        }
    }
    $prepend = @($candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Container })
    $env:PATH = (($prepend + $cleanedEntries) | Select-Object -Unique) -join ';'

    if (-not $env:PYTHON -or $env:PYTHON -match 'WindowsApps' -or -not (Test-Path -LiteralPath $env:PYTHON -PathType Leaf)) {
        $pyExe = $null
        foreach ($dir in $prepend + $cleanedEntries) {
            $candidate = Join-Path $dir 'python.exe'
            if (Test-Path -LiteralPath $candidate -PathType Leaf) {
                $pyExe = $candidate
                break
            }
        }
        if ($pyExe) {
            $env:PYTHON = $pyExe
        }
    }

    if ([string]::IsNullOrWhiteSpace($env:PIULINK_RUST_CACHE_ROOT)) {
        $userCache = [Environment]::GetEnvironmentVariable('PIULINK_RUST_CACHE_ROOT', 'User')
        if (-not [string]::IsNullOrWhiteSpace($userCache)) {
            $env:PIULINK_RUST_CACHE_ROOT = $userCache
        } else {
            $defaultCache = Join-Path $RepoRoot 'work\.rust-target-cache'
            if (Test-Path -LiteralPath (Join-Path $ParentWork '.rust-target-cache')) {
                $defaultCache = Join-Path $ParentWork '.rust-target-cache'
            }
            $env:PIULINK_RUST_CACHE_ROOT = $defaultCache
        }
    }
    New-Item -ItemType Directory -Force -Path $env:PIULINK_RUST_CACHE_ROOT | Out-Null
}

function Step-PatchVersion([string]$Version) {
    if ($Version -notmatch '^(\d+)\.(\d+)\.(\d+)$') {
        throw "Cannot auto-bump non-semver version: $Version"
    }
    return "$($Matches[1]).$($Matches[2]).$([int]$Matches[3] + 1)"
}

function Resolve-HostVersion {
    $cargoToml = Join-Path $RepoRoot 'apps\windows-host\rust-host\Cargo.toml'
    $raw = Get-Content -LiteralPath $cargoToml -Raw
    if ($raw -match '(?m)^version\s*=\s*"([^"]+)"') {
        return $Matches[1].Trim()
    }
    throw "Cannot parse version from $cargoToml."
}

function Resolve-ClientVersion {
    $verFile = Join-Path $RepoRoot 'apps\windows-client\rust-client\installer-version.txt'
    return (Get-Content -LiteralPath $verFile -Raw).Trim()
}

function Resolve-AndroidVersion {
    $gradle = Join-Path $RepoRoot 'piulink-android\app\build.gradle'
    $raw = Get-Content -LiteralPath $gradle -Raw
    $name = if ($raw -match 'versionName\s+"([^"]+)"') { $Matches[1] } else { throw 'Cannot parse Android versionName.' }
    $code = if ($raw -match 'versionCode\s*=\s*(\d+)') { $Matches[1] } else { throw 'Cannot parse Android versionCode.' }
    return @{ Name = $name; Code = $code }
}

function Resolve-LinuxSuiteVersion {
    $verFile = Join-Path $RepoRoot 'apps\linux-suite\VERSION'
    if (Test-Path -LiteralPath $verFile -PathType Leaf) {
        return (Get-Content -LiteralPath $verFile -Raw).Trim()
    }
    $cargoToml = Join-Path $RepoRoot 'apps\linux-suite\rust-suite\Cargo.toml'
    $raw = Get-Content -LiteralPath $cargoToml -Raw
    if ($raw -match '(?m)^version\s*=\s*"([^"]+)"') {
        return $Matches[1].Trim()
    }
    throw "Cannot parse version from $cargoToml."
}

function Set-CargoTomlPackageVersion([string]$RelPath, [string]$NewVersion) {
    $full = Join-Path $RepoRoot ($RelPath -replace '/', '\')
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        throw "Missing Cargo.toml for version bump: $RelPath"
    }
    $raw = Get-Content -LiteralPath $full -Raw
    $pkgName = if ($raw -match '(?m)^name\s*=\s*"([^"]+)"') { $Matches[1].Trim() } else { $null }
    $updated = [regex]::Replace($raw, '(?m)^(version\s*=\s*")([^"]+)(")', "`${1}$NewVersion`$3", 1)
    [IO.File]::WriteAllText($full, $updated, [System.Text.UTF8Encoding]::new($false))
    return $pkgName
}

function Sync-CargoLockPackageVersions([string]$RelLockPath, [hashtable]$PackageVersions) {
    if (-not $PackageVersions -or $PackageVersions.Count -eq 0) { return $false }
    $full = Join-Path $RepoRoot ($RelLockPath -replace '/', '\')
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { return $false }
    $raw = Get-Content -LiteralPath $full -Raw
    $updated = $raw
    foreach ($entry in $PackageVersions.GetEnumerator()) {
        $escapedName = [regex]::Escape([string]$entry.Key)
        $ver = [string]$entry.Value
        $pattern = "(?m)(^\[\[package\]\]\r?\nname\s*=\s*""$escapedName""\r?\nversion\s*=\s*"")([^""]+)("")"
        $updated = [regex]::Replace($updated, $pattern, "`${1}$ver`$3")
    }
    if ($updated -ne $raw) {
        [IO.File]::WriteAllText($full, $updated, [System.Text.UTF8Encoding]::new($false))
        return $true
    }
    return $false
}

function Invoke-BumpSelectedVersions([switch]$BumpWin, [switch]$BumpAnd, [switch]$BumpLin) {
    $bumpedFiles = @()
    $rootLockUpdates = @{}
    if ($BumpWin) {
        $curHost = Resolve-HostVersion
        $nextHost = Step-PatchVersion $curHost
        foreach ($cargoRel in @(
            'crates/piulink-host-core/Cargo.toml',
            'apps/windows-host/rust-host/Cargo.toml',
            'apps/windows-client/rust-client/Cargo.toml'
        )) {
            $pkgName = Set-CargoTomlPackageVersion $cargoRel $nextHost
            $bumpedFiles += $cargoRel
            if ($pkgName) { $rootLockUpdates[$pkgName] = $nextHost }
        }

        $clientVerFile = Join-Path $RepoRoot 'apps\windows-client\rust-client\installer-version.txt'
        [IO.File]::WriteAllText($clientVerFile, "$nextHost`n", [System.Text.UTF8Encoding]::new($false))
        $bumpedFiles += 'apps/windows-client/rust-client/installer-version.txt'

        $wixProjRel = 'apps/windows-host/installers/PiuLink.Host.Setup/PiuLink.Host.Setup.wixproj'
        $wixProjFull = Join-Path $RepoRoot ($wixProjRel -replace '/', '\')
        if (Test-Path -LiteralPath $wixProjFull -PathType Leaf) {
            $wixRaw = Get-Content -LiteralPath $wixProjFull -Raw
            $wixUpdated = [regex]::Replace(
                $wixRaw,
                '(<PiuLinkRustHostVersion[^>]*>)[^<]+(</PiuLinkRustHostVersion>)',
                "`${1}$nextHost`$2",
                1
            )
            if ($wixUpdated -ne $wixRaw) {
                [IO.File]::WriteAllText($wixProjFull, $wixUpdated, [System.Text.UTF8Encoding]::new($false))
                $bumpedFiles += $wixProjRel
            }
        }
    }
    if ($BumpAnd) {
        $curAnd = Resolve-AndroidVersion
        $nextAnd = Step-PatchVersion $curAnd.Name
        $nextCode = [int]$curAnd.Code + 1
        $gradle = Join-Path $RepoRoot 'piulink-android\app\build.gradle'
        $raw = Get-Content -LiteralPath $gradle -Raw
        $raw = [regex]::Replace($raw, '(?m)(versionName\s+")([^"]+)(")', "`${1}$nextAnd`$3", 1)
        $raw = [regex]::Replace($raw, '(?m)(versionCode\s*=\s*)(\d+)', "`${1}$nextCode", 1)
        [IO.File]::WriteAllText($gradle, $raw, [System.Text.UTF8Encoding]::new($false))
        $bumpedFiles += 'piulink-android/app/build.gradle'
    }
    if ($BumpLin) {
        $curLin = Resolve-LinuxSuiteVersion
        $nextLin = Step-PatchVersion $curLin
        $linSuiteLockUpdates = @{}
        foreach ($cargoRel in @(
            'apps/linux-host/rust-host/Cargo.toml',
            'apps/linux-client/rust-client/Cargo.toml',
            'apps/linux-suite/rust-suite/Cargo.toml'
        )) {
            $pkgName = Set-CargoTomlPackageVersion $cargoRel $nextLin
            $bumpedFiles += $cargoRel
            if ($pkgName) {
                if ($cargoRel -eq 'apps/linux-suite/rust-suite/Cargo.toml') {
                    $linSuiteLockUpdates[$pkgName] = $nextLin
                } else {
                    $rootLockUpdates[$pkgName] = $nextLin
                }
            }
        }
        if (Sync-CargoLockPackageVersions 'apps/linux-suite/rust-suite/Cargo.lock' $linSuiteLockUpdates) {
            $bumpedFiles += 'apps/linux-suite/rust-suite/Cargo.lock'
        }
        $linVerFile = Join-Path $RepoRoot 'apps\linux-suite\VERSION'
        if (Test-Path -LiteralPath $linVerFile -PathType Leaf) {
            [IO.File]::WriteAllText($linVerFile, "$nextLin`n", [System.Text.UTF8Encoding]::new($false))
            $bumpedFiles += 'apps/linux-suite/VERSION'
        }
    }
    if (Sync-CargoLockPackageVersions 'Cargo.lock' $rootLockUpdates) {
        $bumpedFiles += 'Cargo.lock'
    }
    return @($bumpedFiles | Select-Object -Unique)
}

function Resolve-OptionalDir([string[]]$Candidates) {
    foreach ($dir in $Candidates) {
        if (-not [string]::IsNullOrWhiteSpace($dir) -and (Test-Path -LiteralPath $dir -PathType Container)) {
            return (Resolve-Path -LiteralPath $dir).Path
        }
    }
    return ''
}

function Resolve-DefaultInputDir([string[]]$Candidates, [string]$Label) {
    $found = Resolve-OptionalDir $Candidates
    if ($found) { return $found }
    if ($DryRun) { return $Candidates[0] }
    throw "Cannot locate $Label. Pass it explicitly."
}

function Sync-AndroidSigningFiles([string]$SourceDir) {
    if ([string]::IsNullOrWhiteSpace($SourceDir)) { return }
    $androidRoot = Join-Path $RepoRoot 'piulink-android'
    foreach ($name in 'local.properties', 'keystore.properties') {
        $src = Join-Path $SourceDir $name
        $dst = Join-Path $androidRoot $name
        if ((Test-Path -LiteralPath $src -PathType Leaf) -and -not (Test-Path -LiteralPath $dst -PathType Leaf)) {
            Copy-Item -LiteralPath $src -Destination $dst -Force
        }
    }
}

function Find-LlvmNm([string]$AndroidRoot) {
    $sdk = $env:ANDROID_HOME
    $localProps = Join-Path $AndroidRoot 'local.properties'
    if (Test-Path -LiteralPath $localProps -PathType Leaf) {
        $line = Get-Content -LiteralPath $localProps | Where-Object { $_ -like 'sdk.dir=*' } | Select-Object -First 1
        if ($line) { $sdk = $line.Substring(8).Replace('\:', ':').Replace('\\', '\') }
    }
    if (-not $sdk) { return $null }
    $ndkBase = Join-Path $sdk 'ndk'
    if (-not (Test-Path -LiteralPath $ndkBase -PathType Container)) { return $null }
    $ndk = Get-ChildItem -LiteralPath $ndkBase -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ndk) { return $null }
    $nm = Join-Path $ndk.FullName 'toolchains\llvm\prebuilt\windows-x86_64\bin\llvm-nm.exe'
    if (Test-Path -LiteralPath $nm -PathType Leaf) { return $nm }
    return $null
}

function Invoke-PreflightChecks([string[]]$Tags) {
    Write-Phase 'Running Preflight Checks'
    if ($Windows -and -not $SkipBuild) {
        if ([string]::IsNullOrWhiteSpace($RustEngineDir) -or -not (Test-Path -LiteralPath (Join-Path $RustEngineDir 'codecs\ffmpeg.exe') -PathType Leaf)) {
            throw "RustEngineDir must contain codecs\\ffmpeg.exe (current: '$RustEngineDir')."
        }
    }
    if (-not $SkipGitHub) {
        & gh auth status 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) {
            throw 'GitHub CLI (gh) is not authenticated. Run `gh auth login` first.'
        }
        if (-not $AllowOverwrite) {
            foreach ($tag in $Tags) {
                $null = & gh release view $tag -R ATIpiu/PiuLink-Community --json tagName 2>$null
                if ($LASTEXITCODE -eq 0) {
                    throw "GitHub release '$tag' already exists. Pass -BumpVersion to advance version or -AllowOverwrite to update it."
                }
            }
        }
    }
    if (-not $SkipSite) {
        $defaultKey = Join-Path $env:USERPROFILE '.piulink-keys\update-signing-ed25519.pkcs8.b64'
        if ([string]::IsNullOrWhiteSpace($env:PIULINK_UPDATE_SIGNING_KEY) -and -not (Test-Path -LiteralPath $defaultKey -PathType Leaf)) {
            throw "No Ed25519 update signing key found at $defaultKey or PIULINK_UPDATE_SIGNING_KEY."
        }
    }
    if (-not $SkipQuark) {
        if (-not (Test-Path -LiteralPath $QuarkArchiveScript -PathType Leaf)) {
            throw "Quark archive script not found at $QuarkArchiveScript. Restore it or pass -SkipQuark."
        }
        if (-not (Test-Path -LiteralPath $QuarkCli -PathType Leaf)) {
            throw "Quark CLI not found at $QuarkCli."
        }
    }
    if ($Linux -and -not $SkipBuild) {
        $probe = & ssh -o ConnectTimeout=5 $LinuxBuildHost "echo ok" 2>&1
        if ($LASTEXITCODE -ne 0 -or ($probe -join '') -notmatch 'ok') {
            throw "Cannot reach Linux build host '$LinuxBuildHost' over SSH."
        }
    }
}

function Start-WindowsMsiJobs(
    [string]$OutBase,
    [string]$HostVersion,
    [string]$EngineDir,
    [string]$ShareDir
) {
    $hostOut = Join-Path $OutBase 'host-msi'
    $clientOut = Join-Path $OutBase 'client-msi'
    New-Item -ItemType Directory -Force -Path $hostOut, $clientOut | Out-Null
    Remove-Item -LiteralPath (Join-Path $RepoRoot 'work\direct-tunnel-build\piulink-direct.exe') -Force -ErrorAction SilentlyContinue

    $pwshExe = (Get-Command pwsh.exe -ErrorAction SilentlyContinue).Source
    if (-not $pwshExe) { $pwshExe = 'pwsh.exe' }

    $hostJob = Start-Job -ScriptBlock {
        param($repoRoot, $hostOut, $hostVer, $engineDir, $shareDir, $pureRust, $cacheRoot, $pyExe, $pwshExe, $pathEnv)
        $ErrorActionPreference = 'Stop'
        $env:PATH = $pathEnv
        $env:PIULINK_RUST_CACHE_ROOT = $cacheRoot
        if ($pyExe) { $env:PYTHON = $pyExe }
        Set-Location $repoRoot
        $argsList = @(
            (Join-Path $repoRoot 'apps\windows-host\installers\PiuLink.Host.Setup\PiuLink.Host.Setup.wixproj'),
            '-c', 'Release',
            '-m:1',
            '-o', $hostOut,
            '-p:PiuLinkPublicPreview=1',
            "-p:PiuLinkPureRust=$pureRust",
            "-p:PiuLinkPowerShellExecutable=$pwshExe",
            '-p:NuGetAudit=false'
        )
        if (-not [string]::IsNullOrWhiteSpace($engineDir)) {
            $argsList += "-p:PiuLinkRustEngineDirectory=$engineDir"
        }
        if ($pureRust -eq '1') {
            $argsList += "-p:PiuLinkRustHostVersion=$hostVer"
        }
        if (-not [string]::IsNullOrWhiteSpace($shareDir)) {
            $argsList += "-p:PiuLinkPrebuiltShareDirectory=$shareDir"
        }
        & dotnet build @argsList
        if ($LASTEXITCODE -ne 0) { throw 'Windows Host MSI build failed.' }
    } -ArgumentList $RepoRoot, $hostOut, $HostVersion, $EngineDir, $ShareDir, $PiuLinkPureRust, $env:PIULINK_RUST_CACHE_ROOT, $env:PYTHON, $pwshExe, $env:PATH

    $clientJob = Start-Job -ScriptBlock {
        param($repoRoot, $clientOut, $cacheRoot, $pyExe, $pathEnv)
        $ErrorActionPreference = 'Stop'
        $env:PATH = $pathEnv
        $env:PIULINK_RUST_CACHE_ROOT = $cacheRoot
        if ($pyExe) { $env:PYTHON = $pyExe }
        Set-Location $repoRoot
        & dotnet build (Join-Path $repoRoot 'apps\windows-client\installers\PiuLink.Client.Setup\PiuLink.Client.Setup.wixproj') `
            -c Release -o $clientOut -p:NuGetAudit=false
        if ($LASTEXITCODE -ne 0) { throw 'Windows Client MSI build failed.' }
    } -ArgumentList $RepoRoot, $clientOut, $env:PIULINK_RUST_CACHE_ROOT, $env:PYTHON, $env:PATH

    return @{ HostJob = $hostJob; ClientJob = $clientJob; HostOut = $hostOut; ClientOut = $clientOut }
}

function Complete-WindowsSuiteBundle(
    [hashtable]$MsiState,
    [string]$OutBase,
    [string]$StageDir,
    [string]$HostVersion,
    [string]$ClientVersion
) {
    foreach ($label in 'HostJob', 'ClientJob') {
        $job = $MsiState[$label]
        Wait-Job $job | Out-Null
        $out = Receive-Job $job -ErrorAction Continue
        $state = $job.State
        Remove-Job $job -Force
        if ($out) { $out | Write-Host }
        if ($state -ne 'Completed') { throw "Windows $label ended with state: $state" }
    }

    $suiteOut = Join-Path $OutBase 'suite-out'
    $suiteVerify = Join-Path $OutBase 'suite-verify'
    New-Item -ItemType Directory -Force -Path $suiteOut | Out-Null

    $hostMsi = Join-Path $MsiState.HostOut 'zh-CN\PiuLink.Host.Setup.msi'
    $clientMsi = Join-Path $MsiState.ClientOut "zh-CN\PiuLink-Client-$ClientVersion-win-x64.msi"
    & (Join-Path $RepoRoot 'apps\windows-suite\Build-WindowsSuite.ps1') `
        -HostMsi $hostMsi -ClientMsi $clientMsi -SuiteVersion $HostVersion -OutputDirectory $suiteOut
    if ($LASTEXITCODE -ne 0) { throw 'Windows Suite bundle build failed.' }

    $bundleName = "PiuLink-Windows-$HostVersion-win-x64.exe"
    $bundlePath = Join-Path $suiteOut $bundleName
    if (Test-Path -LiteralPath $suiteVerify) {
        Remove-Item -LiteralPath $suiteVerify -Recurse -Force
    }
    & (Join-Path $RepoRoot 'apps\windows-suite\Test-WindowsSuite.ps1') `
        -Bundle $bundlePath -HostMsi $hostMsi -ClientMsi $clientMsi -WorkDirectory $suiteVerify
    if ($LASTEXITCODE -ne 0) { throw 'Windows Suite verification failed.' }

    $stagedExe = Join-Path $StageDir $bundleName
    Copy-Item -LiteralPath $bundlePath -Destination $stagedExe -Force
    return $stagedExe
}

function Start-LinuxSuiteJob([string]$StageDir, [string]$LinuxVersion, [string]$RemoteHost, [string]$RemoteDir, [string]$MaxGlibc = '') {
    $runId = "{0}-{1}-{2}" -f $LinuxVersion, (Get-Date -Format 'yyyyMMddHHmmss'), $PID
    $syncTgz = Join-Path ([IO.Path]::GetTempPath()) "piulink-linux-sync-$runId.tar.gz"
    Remove-Item -LiteralPath $syncTgz -Force -ErrorAction SilentlyContinue
    Push-Location $RepoRoot
    try {
        $items = @('Cargo.toml', 'Cargo.lock', 'crates', 'engines', 'packages/localization', 'apps/linux-host', 'apps/linux-client', 'apps/linux-suite', 'apps/windows-client/file-transfer', 'apps/windows-client/rust-client', 'apps/windows-host/rust-host', 'tools/build-linux-deb.py', 'licenses', 'LICENSE.md') |
            Where-Object { Test-Path -LiteralPath $_ }
        & tar --exclude='target' --exclude='*.pdb' --exclude='*.rlib' --exclude='Debug' --exclude='Release' -czf $syncTgz @items
        if ($LASTEXITCODE -ne 0) { throw 'Failed to pack Linux source archive.' }
    } finally {
        Pop-Location
    }

    return Start-Job -ScriptBlock {
        param($syncTgz, $stageDir, $linuxVer, $remoteHost, $remoteDir, $maxGlibc, $runId, $pathEnv)
        $ErrorActionPreference = 'Stop'
        $env:PATH = $pathEnv
        function Quote-Posix([string]$Value) {
            return "'" + ($Value -replace "'", "'\''") + "'"
        }
        try {
            $remoteTgz = "/tmp/piulink-linux-sync-$runId.tar.gz"
            $remoteHome = (& ssh -o BatchMode=yes $remoteHost 'printf %s "$HOME"').Trim()
            if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($remoteHome)) { throw 'Failed to resolve remote HOME directory.' }
            $resolvedRemoteDir = if ($remoteDir -eq '~') {
                $remoteHome
            } elseif ($remoteDir.StartsWith('~/')) {
                "$remoteHome/$($remoteDir.Substring(2))"
            } else {
                $remoteDir
            }
            $remoteWorkDir = "$($resolvedRemoteDir.TrimEnd('/'))/build-$runId"
            & scp -q $syncTgz "${remoteHost}:$remoteTgz"
            if ($LASTEXITCODE -ne 0) { throw 'scp Linux source archive failed.' }

            $debName = "piulink-suite_${linuxVer}_amd64.deb"
            $qRemoteWorkDir = Quote-Posix $remoteWorkDir
            $qRemoteTgz = Quote-Posix $remoteTgz
            $qLinuxVer = Quote-Posix $linuxVer
            $qDebPath = Quote-Posix "target/suite-dist/$debName"
            $qMaxGlibc = Quote-Posix $maxGlibc.Trim()
            $maxGlibcArg = if ([string]::IsNullOrWhiteSpace($maxGlibc)) { '' } else { " --max-glibc $qMaxGlibc" }
            $remoteScript = @"
set -euo pipefail
export PATH="`$HOME/.cargo/bin:`$HOME/.local/bin:`$PATH"
trap 'rm -f $qRemoteTgz' EXIT
REMOTE_GLIBC="`$(ldd --version 2>/dev/null | head -n 1 || echo unknown)"
echo "Linux build host glibc: `$REMOTE_GLIBC"
ZIG_GLIBC=$qMaxGlibc
CARGO_SUBCMD="build"
CARGO_TARGET_ARGS=()
RELEASE_DIR="target/release"
if [ -n "`$ZIG_GLIBC" ] && command -v cargo-zigbuild >/dev/null 2>&1; then
  echo "Low-glibc helper active: cargo-zigbuild (target glibc `$ZIG_GLIBC)"
  CARGO_SUBCMD="zigbuild"
  CARGO_TARGET_ARGS=(--target "x86_64-unknown-linux-gnu.`$ZIG_GLIBC")
  RELEASE_DIR="target/x86_64-unknown-linux-gnu/release"
elif command -v cargo-zigbuild >/dev/null 2>&1; then
  echo "Low-glibc helper available: cargo-zigbuild (pass -LinuxMaxGlibc e.g. 2.31 or 2.35 to enable)"
elif command -v docker >/dev/null 2>&1; then
  echo "Low-glibc helper available: docker"
else
  echo "Note: neither cargo-zigbuild nor docker found on build host; native glibc will be used."
fi
mkdir -p $qRemoteWorkDir
tar -xzf $qRemoteTgz -C $qRemoteWorkDir
rm -f $qRemoteTgz
cd $qRemoteWorkDir
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path apps/linux-suite/rust-suite/Cargo.toml --bins
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path apps/linux-host/rust-host/Cargo.toml --bins
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path apps/linux-client/rust-client/Cargo.toml --bins
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path engines/rust/host/Cargo.toml --bin piulink-stream-host
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path engines/rust/integration/linux-player/Cargo.toml --bin piulink-linux-player
cargo "`$CARGO_SUBCMD" --release "`${CARGO_TARGET_ARGS[@]}" --manifest-path engines/rust/tunnel/Cargo.toml --bin piulink-direct
mkdir -p target/suite-bin target/suite-dist
cp -f "apps/linux-suite/rust-suite/`$RELEASE_DIR/piulink-suite" "`$RELEASE_DIR/piulink-linux-host" "`$RELEASE_DIR/piulink-linux-client" "`$RELEASE_DIR/piulink-stream-host" "`$RELEASE_DIR/piulink-linux-player" "`$RELEASE_DIR/piulink-direct" target/suite-bin/
./target/suite-bin/piulink-suite package-deb --bin-dir target/suite-bin --out target/suite-dist --version $qLinuxVer$maxGlibcArg
if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb -c $qDebPath | grep -E '(^|[[:space:]])\./usr/bin/piulink-direct$' >/dev/null || { echo "ERROR: piulink-direct missing from $debName" >&2; exit 1; }
fi
ls -lh $qDebPath
"@
            & ssh $remoteHost ($remoteScript -replace "`r", '')
            if ($LASTEXITCODE -ne 0) { throw 'Remote Linux Suite build failed.' }

            $localDeb = Join-Path $stageDir $debName
            & scp -q "${remoteHost}:$remoteWorkDir/target/suite-dist/$debName" $localDeb
            if ($LASTEXITCODE -ne 0) { throw 'scp Linux DEB back failed.' }
            return $localDeb
        } finally {
            Remove-Item -LiteralPath $syncTgz -Force -ErrorAction SilentlyContinue
        }
    } -ArgumentList $syncTgz, $StageDir, $LinuxVersion, $RemoteHost, $RemoteDir, $LinuxMaxGlibc, $runId, $env:PATH
}

function Build-AndroidRelease([string]$StageDir, [string]$AndroidVersion, [string]$SigningDir) {
    $androidRoot = Join-Path $RepoRoot 'piulink-android'
    Sync-AndroidSigningFiles $SigningDir

    Push-Location $androidRoot
    try {
        $gradle = '.\gradlew.bat'
        $armTasks = @('-PpiulinkAbi=arm64-v8a', ':app:verifyReleaseSigningConfiguration', ':app:testNonRootReleaseUnitTest')
        if ($RunAndroidLint) {
            $armTasks += ':app:lintNonRootRelease'
        }
        $armTasks += ':app:assembleNonRootRelease'
        & $gradle @armTasks --console=plain
        if ($LASTEXITCODE -ne 0) { throw 'Android arm64-v8a verification/build failed.' }

        $armName = "PiuLink-Android-$AndroidVersion-nonRoot-arm64-v8a-release.apk"
        $armSrc = Join-Path $androidRoot "app\build\outputs\apk\nonRoot\release\$armName"
        $armDst = Join-Path $StageDir $armName
        Copy-Item -LiteralPath $armSrc -Destination $armDst -Force
        & (Join-Path $RepoRoot 'tools\Get-VerifiedAndroidRelease.ps1') -ApkPath $armDst -Architecture arm64-v8a
        if ($LASTEXITCODE -ne 0) { throw 'Android arm64-v8a verification failed.' }

        $nm = Find-LlvmNm $androidRoot
        if (-not $nm) {
            Write-Warning "Fast-fail JNI export check skipped: llvm-nm not found for $androidRoot."
        }
        if ($nm) {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [System.IO.Compression.ZipFile]::OpenRead($armDst)
            $tmpSo = Join-Path ([IO.Path]::GetTempPath()) ("libmoonlight-core-" + [guid]::NewGuid() + ".so")
            try {
                $entry = $zip.GetEntry('lib/arm64-v8a/libmoonlight-core.so')
                if ($null -eq $entry) { throw 'lib/arm64-v8a/libmoonlight-core.so missing in APK.' }
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $tmpSo, $true)
                $syms = @(& $nm -D $tmpSo | Select-String 'Java_com_limelight_piulink_NativeTunnel_')
                if ($syms.Count -lt 9) {
                    throw "Fast-fail check: expected 9 NativeTunnel JNI exports in libmoonlight-core.so, found $($syms.Count)."
                }
            } finally {
                $zip.Dispose()
                Remove-Item -LiteralPath $tmpSo -Force -ErrorAction SilentlyContinue
            }
        }

        & $gradle :app:assembleNonRootRelease --console=plain
        if ($LASTEXITCODE -ne 0) { throw 'Android universal build failed.' }
        $uniName = "PiuLink-Android-$AndroidVersion-nonRoot-universal-release.apk"
        $uniSrc = Join-Path $androidRoot "app\build\outputs\apk\nonRoot\release\$uniName"
        $uniDst = Join-Path $StageDir $uniName
        Copy-Item -LiteralPath $uniSrc -Destination $uniDst -Force
        & (Join-Path $RepoRoot 'tools\Get-VerifiedAndroidRelease.ps1') -ApkPath $uniDst -Architecture universal
        if ($LASTEXITCODE -ne 0) { throw 'Android universal verification failed.' }
    } finally {
        Pop-Location
    }
}

function Start-GitHubReleaseJob([string]$Tag, [string]$Title, [string[]]$Files, [string]$BodyFile) {
    return Start-Job -ScriptBlock {
        param($repoRoot, $tag, $title, $files, $bodyFile, $pathEnv)
        $ErrorActionPreference = 'Stop'
        $env:PATH = $pathEnv
        Set-Location $repoRoot
        $sumsDir = Join-Path ([IO.Path]::GetTempPath()) ("piulink-sha-" + $tag)
        New-Item -ItemType Directory -Force -Path $sumsDir | Out-Null
        $sumsPath = Join-Path $sumsDir 'SHA256SUMS.txt'
        $sumLines = foreach ($f in $files) {
            "$((Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant()) *$(Split-Path -Leaf $f)"
        }
        [IO.File]::WriteAllLines($sumsPath, @($sumLines))
        $uploadFiles = @($files) + $sumsPath
        $existing = & gh release view $tag -R ATIpiu/PiuLink-Community --json tagName 2>$null
        if ($LASTEXITCODE -eq 0 -and $existing) {
            & gh release upload $tag @uploadFiles -R ATIpiu/PiuLink-Community --clobber
        } elseif ($bodyFile -and (Test-Path -LiteralPath $bodyFile -PathType Leaf)) {
            & gh release create $tag @uploadFiles -R ATIpiu/PiuLink-Community --target main --title $title --notes-file $bodyFile
        } else {
            & gh release create $tag @uploadFiles -R ATIpiu/PiuLink-Community --target main --title $title --generate-notes
        }
        if ($LASTEXITCODE -ne 0) { throw "GitHub Release operation failed for $tag." }
    } -ArgumentList $RepoRoot, $Tag, $Title, $Files, $BodyFile, $env:PATH
}

function Write-Sha256Sums([string]$Directory) {
    $files = Get-ChildItem -LiteralPath $Directory -File |
        Where-Object { $_.Name -notlike 'SHA256SUMS*' } |
        Sort-Object Name
    $lines = foreach ($file in $files) {
        "$((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()) *$($file.Name)"
    }
    [IO.File]::WriteAllLines((Join-Path $Directory 'SHA256SUMS.txt'), $lines)
}

function Deploy-VpsDelta([string]$SiteDist, [string]$HostName, [string]$ReleaseSlug) {
    $indexHtml = Get-Content -LiteralPath (Join-Path $SiteDist 'index.html') -Raw
    if ($indexHtml -notmatch 'src="/piulink/assets/' -or $indexHtml -notmatch 'href="/piulink/assets/') {
        throw 'Refusing VPS deployment: dist/index.html does not use /piulink/assets/.'
    }
    $includeItems = @('index.html', 'assets')
    $hasHelp = Test-Path -LiteralPath (Join-Path $SiteDist 'help') -PathType Container
    $hasSitemap = Test-Path -LiteralPath (Join-Path $SiteDist 'sitemap.xml') -PathType Leaf
    if ($hasHelp) { $includeItems += 'help' }
    if ($hasSitemap) { $includeItems += 'sitemap.xml' }

    $removeTargets = @('"$rel/piulink/assets"', '"$rel/piulink/index.html"')
    if ($hasHelp) { $removeTargets += '"$rel/piulink/help"' }
    if ($hasSitemap) { $removeTargets += '"$rel/piulink/sitemap.xml"' }
    foreach ($asset in @('announcements.json', 'assist.sh')) {
        if (Test-Path -LiteralPath (Join-Path $SiteDist $asset) -PathType Leaf) {
            $includeItems += $asset
            $removeTargets += ('"$rel/piulink/' + $asset + '"')
        }
    }
    $removeCmd = "rm -rf $($removeTargets -join ' ')"

    $deltaTgz = Join-Path ([IO.Path]::GetTempPath()) "piulink-delta-$ReleaseSlug.tgz"
    $remoteTgz = "/tmp/piulink-delta-$ReleaseSlug.tgz"
    & tar -C $SiteDist -czf $deltaTgz @includeItems
    if ($LASTEXITCODE -ne 0) { throw 'Failed to create VPS delta archive.' }
    try {
        & scp $deltaTgz "${HostName}:$remoteTgz"
        if ($LASTEXITCODE -ne 0) { throw 'Failed to upload VPS delta archive.' }
        $remoteScript = @"
set -euo pipefail
suffix=`$(cut -d- -f1 /proc/sys/kernel/random/uuid)
rel="/var/www/atipiu-blog/releases/piulink-$ReleaseSlug-`$suffix"
mkdir -p "`$rel"
cp -al /var/www/atipiu-blog/current/. "`$rel/"
$removeCmd
tar -xzf "$remoteTgz" -C "`$rel/piulink"
chmod -R a+rX "`$rel/piulink/assets"
[ -d "`$rel/piulink/help" ] && chmod -R a+rX "`$rel/piulink/help"
chmod 644 "`$rel/piulink/index.html"
[ -f "`$rel/piulink/announcements.json" ] && chmod 644 "`$rel/piulink/announcements.json"
[ -f "`$rel/piulink/assist.sh" ] && chmod 644 "`$rel/piulink/assist.sh"
[ -f "`$rel/piulink/sitemap.xml" ] && chmod 644 "`$rel/piulink/sitemap.xml"
ln -sfn "`$rel" /var/www/atipiu-blog/current_tmp
mv -Tf /var/www/atipiu-blog/current_tmp /var/www/atipiu-blog/current
rm -f "$remoteTgz"
readlink /var/www/atipiu-blog/current
"@
        & ssh $HostName ($remoteScript -replace "`r", '')
        if ($LASTEXITCODE -ne 0) { throw 'Remote atomic VPS deployment failed.' }
    } finally {
        Remove-Item -LiteralPath $deltaTgz -Force -ErrorAction SilentlyContinue
    }
}

Initialize-ToolchainEnvironment

$bumpedVersionFiles = @()
if ($BumpVersion -and -not $DryRun) {
    $bumpedVersionFiles = Invoke-BumpSelectedVersions -BumpWin:$Windows -BumpAnd:$Android -BumpLin:$Linux
}

$HostVersion = Resolve-HostVersion
$ClientVersion = Resolve-ClientVersion
$AndroidInfo = Resolve-AndroidVersion
$AndroidVersion = $AndroidInfo.Name
$LinuxVersion = Resolve-LinuxSuiteVersion

if ($BumpVersion -and $DryRun) {
    if ($Windows) { $HostVersion = Step-PatchVersion $HostVersion; $ClientVersion = $HostVersion }
    if ($Android) { $AndroidVersion = Step-PatchVersion $AndroidVersion; $AndroidInfo.Code = [string]([int]$AndroidInfo.Code + 1) }
    if ($Linux) { $LinuxVersion = Step-PatchVersion $LinuxVersion }
}

if (-not $OutputDir) {
    $OutputDir = Join-Path $RepoRoot "work\release-run-$HostVersion-$AndroidVersion"
}
$StageDir = Join-Path $OutputDir 'stage'

if (-not $RustEngineDir) {
    $engineCandidates = @(
        (Join-Path $RepoRoot 'work\release-0.2.310-engine'),
        (Join-Path $RepoRoot 'work\release-0308-engine'),
        (Join-Path $ParentWork 'release-0240-0358\engine'),
        (Join-Path $ParentWork 'release-windows-0235-srgb\engine')
    )
    $RustEngineDir = Resolve-DefaultInputDir $engineCandidates 'pre-staged Rust engine runtime (RustEngineDir)'
}
if (-not $PrebuiltShareDir -and $PiuLinkPureRust -ne '1') {
    $PrebuiltShareDir = Resolve-DefaultInputDir @(
        (Join-Path $ParentWork 'release-windows-0235-srgb\host-payload')
    ) 'prebuilt ShareTarget payload (PrebuiltShareDir)'
}
if (-not $AndroidSigningDir) {
    $signingCandidates = @(
        (Join-Path $RepoRoot 'piulink-android'),
        (Join-Path $ParentWork 'android-0353-release-dec02\piulink-android'),
        (Join-Path $ParentWork '..\piulink-android')
    )
    foreach ($cand in $signingCandidates) {
        if ((Test-Path -LiteralPath (Join-Path $cand 'keystore.properties') -PathType Leaf)) {
            $AndroidSigningDir = (Resolve-Path -LiteralPath $cand).Path
            break
        }
    }
    if (-not $AndroidSigningDir -and $Android) {
        $AndroidSigningDir = Resolve-DefaultInputDir $signingCandidates 'Android signing directory (AndroidSigningDir)'
    }
}
if (-not $QuarkCli) {
    $QuarkCli = Join-Path $env:USERPROFILE '.agents\skills\quarkclouddrive\scripts\quark-drive.cjs'
}
if (-not $QuarkArchiveScript) {
    $quarkCandidates = @(
        (Join-Path $RepoRoot 'tools\archive-quark-release.cjs'),
        (Join-Path $ParentWork '..\tools\archive-quark-release.cjs'),
        (Join-Path $ParentWork 'tools\archive-quark-release.cjs')
    )
    foreach ($cand in $quarkCandidates) {
        if (Test-Path -LiteralPath $cand -PathType Leaf) {
            $QuarkArchiveScript = (Resolve-Path -LiteralPath $cand).Path
            break
        }
    }
    if (-not $QuarkArchiveScript) {
        $QuarkArchiveScript = $quarkCandidates[0]
    }
}

$winTag = "windows-$HostVersion"
$androidTag = "android-$AndroidVersion"
$linuxTag = "linux-suite-$LinuxVersion"
$selectedTags = @()
if ($Windows) { $selectedTags += $winTag }
if ($Android) { $selectedTags += $androidTag }
if ($Linux) { $selectedTags += $linuxTag }

if ($DryRun) {
    Write-Phase 'DryRun Summary'
    Write-Host "RepoRoot          : $RepoRoot"
    Write-Host "PIULINK_RUST_CACHE: $env:PIULINK_RUST_CACHE_ROOT"
    Write-Host "Python            : $env:PYTHON"
    Write-Host "Targets           : $($selectedTags -join ', ') (Client $ClientVersion, Android code $($AndroidInfo.Code))"
    Write-Host "OutputDir         : $OutputDir"
    Write-Host "StageDir          : $StageDir"
    Write-Host "RustEngineDir     : $RustEngineDir"
    Write-Host "PrebuiltShareDir  : $PrebuiltShareDir"
    Write-Host "AndroidSigningDir : $AndroidSigningDir"
    Write-Host "QuarkArchive      : $QuarkArchiveScript"
    exit 0
}

Invoke-PreflightChecks -Tags $selectedTags
New-Item -ItemType Directory -Force -Path $OutputDir, $StageDir | Out-Null

# 1. Parallel platform builds + pipelined GitHub Release uploads
$ghReleaseJobs = @()
if (-not $SkipBuild) {
    Write-Phase "Building in Parallel ($($selectedTags -join ', '))"
    $msiState = $null
    $linuxJob = $null

    if ($Windows) {
        $msiState = Start-WindowsMsiJobs -OutBase $OutputDir -HostVersion $HostVersion -EngineDir $RustEngineDir -ShareDir $PrebuiltShareDir
    }
    if ($Linux) {
        $linuxJob = Start-LinuxSuiteJob -StageDir $StageDir -LinuxVersion $LinuxVersion -RemoteHost $LinuxBuildHost -RemoteDir $LinuxRemoteDir -MaxGlibc $LinuxMaxGlibc
    }

    try {
        if ($Android) {
            Build-AndroidRelease -StageDir $StageDir -AndroidVersion $AndroidVersion -SigningDir $AndroidSigningDir
            if (-not $SkipGitHub) {
                $uni = Join-Path $StageDir "PiuLink-Android-$AndroidVersion-nonRoot-universal-release.apk"
                $arm = Join-Path $StageDir "PiuLink-Android-$AndroidVersion-nonRoot-arm64-v8a-release.apk"
                Write-Phase "Uploading GitHub Release ($androidTag)"
                $ghReleaseJobs += Start-GitHubReleaseJob -Tag $androidTag -Title "PiuLink Android $AndroidVersion" -Files @($uni, $arm) -BodyFile $NotesFile
            }
        }
    } finally {
        if ($msiState) {
            $winExe = Complete-WindowsSuiteBundle -MsiState $msiState -OutBase $OutputDir -StageDir $StageDir -HostVersion $HostVersion -ClientVersion $ClientVersion
            if (-not $SkipGitHub) {
                Write-Phase "Uploading GitHub Release ($winTag)"
                $ghReleaseJobs += Start-GitHubReleaseJob -Tag $winTag -Title "PiuLink Windows $HostVersion" -Files @($winExe) -BodyFile $NotesFile
            }
        }
        if ($linuxJob) {
            Wait-Job $linuxJob | Out-Null
            $linOut = Receive-Job $linuxJob -ErrorAction Continue
            $linState = $linuxJob.State
            Remove-Job $linuxJob -Force
            if ($linOut) { $linOut | Write-Host }
            if ($linState -ne 'Completed') { throw "Linux Suite job ended with state: $linState" }
            $debPath = Join-Path $StageDir "piulink-suite_${LinuxVersion}_amd64.deb"
            if (-not $SkipGitHub) {
                Write-Phase "Uploading GitHub Release ($linuxTag)"
                $ghReleaseJobs += Start-GitHubReleaseJob -Tag $linuxTag -Title "PiuLink Linux Suite $LinuxVersion" -Files @($debPath) -BodyFile $NotesFile
            }
        }
    }
} elseif (-not $SkipGitHub) {
    Write-Phase 'Publishing GitHub Releases'
    if ($Windows) {
        $exe = Join-Path $StageDir "PiuLink-Windows-$HostVersion-win-x64.exe"
        $ghReleaseJobs += Start-GitHubReleaseJob -Tag $winTag -Title "PiuLink Windows $HostVersion" -Files @($exe) -BodyFile $NotesFile
    }
    if ($Android) {
        $uni = Join-Path $StageDir "PiuLink-Android-$AndroidVersion-nonRoot-universal-release.apk"
        $arm = Join-Path $StageDir "PiuLink-Android-$AndroidVersion-nonRoot-arm64-v8a-release.apk"
        $ghReleaseJobs += Start-GitHubReleaseJob -Tag $androidTag -Title "PiuLink Android $AndroidVersion" -Files @($uni, $arm) -BodyFile $NotesFile
    }
    if ($Linux) {
        $debPath = Join-Path $StageDir "piulink-suite_${LinuxVersion}_amd64.deb"
        $ghReleaseJobs += Start-GitHubReleaseJob -Tag $linuxTag -Title "PiuLink Linux Suite $LinuxVersion" -Files @($debPath) -BodyFile $NotesFile
    }
}

Write-Sha256Sums $StageDir

foreach ($job in $ghReleaseJobs) {
    Wait-Job $job | Out-Null
    $jobOut = Receive-Job $job -ErrorAction Continue
    $jobState = $job.State
    Remove-Job $job -Force
    if ($jobOut) { $jobOut | Write-Host }
    if ($jobState -ne 'Completed') { throw "GitHub release upload job ended with state: $jobState" }
}

# 2. Update catalog, integrity, and build website
$siteDir = Join-Path $RepoRoot 'sites\downloads'
$siteDist = Join-Path $siteDir 'dist'
if (-not $SkipSite) {
    Write-Phase 'Updating Catalog, Integrity & Building Site'
    Push-Location $RepoRoot
    try {
        $pythonCmd = if ($env:PYTHON) { $env:PYTHON } else { 'python' }
        & $pythonCmd (Join-Path $RepoRoot 'tools\update-release-catalog.py') @selectedTags --local-dir $StageDir --require-signature
        if ($LASTEXITCODE -ne 0) { throw 'update-release-catalog.py failed.' }

        & $pythonCmd (Join-Path $RepoRoot 'tools\sync-public-surfaces.py')
        if ($LASTEXITCODE -ne 0) { throw 'sync-public-surfaces.py failed.' }

        $integrityScript = Join-Path $siteDir 'tools\release-integrity.mjs'
        & node $integrityScript --check
        if ($LASTEXITCODE -ne 0) { throw 'release-integrity --check failed.' }

        if (-not (Test-Path -LiteralPath (Join-Path $siteDir 'node_modules') -PathType Container)) {
            & npm --prefix $siteDir ci --no-audit --no-fund
            if ($LASTEXITCODE -ne 0) { throw 'npm ci failed.' }
        }
        & npm --prefix $siteDir run build -- --base=/piulink/
        if ($LASTEXITCODE -ne 0) { throw 'Website build failed.' }
        & npm --prefix $siteDir run check:seo
        if ($LASTEXITCODE -ne 0) { throw 'Local website SEO check failed.' }
    } finally {
        Pop-Location
    }
}

# 3. Start Quark archive in background + atomic VPS deployment before git push
$quarkTask = $null
if (-not $SkipQuark) {
    Write-Phase 'Starting Quark Drive Archive (Node)'
    $quarkTask = Start-Job -ScriptBlock {
        param($cli, $arch, $stg, $pathEnv)
        $ErrorActionPreference = 'Stop'
        $env:PATH = $pathEnv
        $env:PIULINK_QUARK_CLI = $cli
        & node $arch $stg
        if ($LASTEXITCODE -ne 0) { throw "Quark archive exited with $LASTEXITCODE" }
    } -ArgumentList $QuarkCli, $QuarkArchiveScript, $StageDir, $env:PATH
}

if (-not $SkipVps -and (Test-Path -LiteralPath $siteDist -PathType Container)) {
    Write-Phase "Deploying Delta Bundle Atomically to $VpsHost (Before Git Push)"
    $slug = ($selectedTags -join '-') -replace '[^A-Za-z0-9._-]', ''
    Deploy-VpsDelta -SiteDist $siteDist -HostName $VpsHost -ReleaseSlug $slug
}

if (-not $SkipPush) {
    Write-Phase 'Pushing Release Updates & Verifying Live Sites'
    Push-Location $RepoRoot
    try {
        $stagedPaths = @(
            'updates/channels.json',
            'updates/channels.json.sig',
            'updates/maps/',
            'sites/downloads/src/catalog.js',
            'sites/downloads/src/device.js',
            'sites/downloads/src/Experience.jsx',
            'sites/downloads/src/release-integrity.json',
            'README.md'
        ) + $bumpedVersionFiles
        & git add -- @stagedPaths
        if ($LASTEXITCODE -ne 0) { throw 'git add failed.' }
        $verifyScript = @"
import pathlib, subprocess, tempfile
root = pathlib.Path(r'$RepoRoot')
with tempfile.TemporaryDirectory() as td:
    td_path = pathlib.Path(td)
    cat = td_path / 'channels.json'
    sig = td_path / 'channels.json.sig'
    cat.write_bytes(subprocess.check_output(['git', 'show', ':updates/channels.json'], cwd=root))
    sig.write_bytes(subprocess.check_output(['git', 'show', ':updates/channels.json.sig'], cwd=root))
    subprocess.run(['cargo', 'run', '--quiet', '--locked', '--manifest-path', str(root / 'engines/rust/tunnel/Cargo.toml'), '--bin', 'piulink-update-map', '--', 'verify', str(cat), str(sig)], cwd=root, check=True)
"@
        $pythonCmd = if ($env:PYTHON) { $env:PYTHON } else { 'python' }
        & $pythonCmd -c $verifyScript
        if ($LASTEXITCODE -ne 0) { throw 'Staged updates/channels.json and updates/channels.json.sig failed Ed25519 verification.' }
        $pending = & git diff --cached --name-only -- @stagedPaths
        if ($pending) {
            & git commit -m "chore(release): publish $($selectedTags -join ' & ') catalog and website" -- @stagedPaths
            if ($LASTEXITCODE -ne 0) { throw 'git commit failed.' }
        }
        $pushRemote = 'origin'
        $communityUrl = & git remote get-url community 2>$null
        if ($LASTEXITCODE -eq 0 -and $communityUrl -match 'ATIpiu/PiuLink-Community') {
            $pushRemote = 'community'
        }
        & git push $pushRemote HEAD:main
        if ($LASTEXITCODE -ne 0) { throw "git push $pushRemote HEAD:main failed." }
        if ($pushRemote -ne 'origin') {
            & git push origin HEAD:main
            if ($LASTEXITCODE -ne 0) { Write-Warning 'git push origin HEAD:main failed; community was pushed.' }
        }

        if (-not $NoWaitCi) {
            $pushedHead = (& git rev-parse HEAD | Out-String).Trim()
            if ($LASTEXITCODE -ne 0 -or -not $pushedHead) { throw 'git rev-parse HEAD failed.' }

            $runId = $null
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                Start-Sleep -Seconds 3
                $runsRaw = & gh run list -R ATIpiu/PiuLink-Community --workflow=website.yml --branch main --limit 10 --json databaseId,headSha
                if ($LASTEXITCODE -ne 0) { throw 'gh run list failed.' }
                $runs = ($runsRaw | Out-String) | ConvertFrom-Json
                $matched = $runs | Where-Object { $_.headSha -eq $pushedHead } | Select-Object -First 1
                if ($matched) {
                    $runId = [string]$matched.databaseId
                    break
                }
            }
            if (-not $runId) { throw "Timed out waiting for website.yml workflow run for commit $pushedHead." }
            & gh run watch $runId -R ATIpiu/PiuLink-Community --exit-status
            if ($LASTEXITCODE -ne 0) { throw 'website.yml workflow failed.' }
            & node (Join-Path $siteDir 'tools\check-live-seo.mjs')
            if ($LASTEXITCODE -ne 0) { throw 'check-live-seo.mjs failed.' }
        }
    } finally {
        Pop-Location
    }
}

if ($SyncKnowledge) {
    Write-Phase 'Syncing Support Knowledge Base'
    & (Join-Path $RepoRoot 'tools\Sync-SupportKnowledge.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'Sync-SupportKnowledge.ps1 failed.' }
}

if ($quarkTask) {
    Wait-Job $quarkTask | Out-Null
    $qOut = Receive-Job $quarkTask -ErrorAction Continue
    $qState = $quarkTask.State
    Remove-Job $quarkTask -Force
    if ($qOut) { $qOut | Write-Host }
    if ($qState -ne 'Completed') { throw "Quark archive job ended with state: $qState" }
}

Write-Phase "Release Complete ($($selectedTags -join ', '))"
Get-Content -LiteralPath (Join-Path $StageDir 'SHA256SUMS.txt')
