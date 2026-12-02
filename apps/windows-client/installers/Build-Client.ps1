[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [string]$Runtime = 'win-x64',
    [string]$OutputDirectory,
    [string]$EngineDirectory,
    [string]$QtEngineDirectory,
    [ValidateSet('Standalone', 'Compact')]
    [string]$DistributionMode = 'Standalone',
    [switch]$ChineseEnglishOnly,
    [switch]$SkipArchive
)

$ErrorActionPreference = 'Stop'
$clientRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$repoRoot = [IO.Path]::GetFullPath((Join-Path $clientRoot '..\..'))
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    $OutputDirectory = Join-Path $repoRoot "artifacts\windows-client\$Runtime"
}
if ($EngineDirectory -and !$QtEngineDirectory) {
    $QtEngineDirectory = $EngineDirectory
}
if ([string]::IsNullOrWhiteSpace($QtEngineDirectory)) {
    $revision = (Get-Content -LiteralPath (Join-Path $clientRoot 'engine\upstream.json') -Raw | ConvertFrom-Json).piulinkRevision
    $QtEngineDirectory = Join-Path $repoRoot "artifacts\windows-engine\PiuLink-Client-6.1.0-piulink.$revision-x64"
}
$resolvedQtEngine = [IO.Path]::GetFullPath($QtEngineDirectory)
if (!(Test-Path -LiteralPath (Join-Path $resolvedQtEngine 'PiuLink-Stream.exe')) -and !(Test-Path -LiteralPath (Join-Path $resolvedQtEngine 'PiuLink-Moonlight.exe'))) {
    throw "Qt Moonlight payload is missing: $resolvedQtEngine. Run engine\Build-Engine.ps1 first."
}

$resolvedOutput = [IO.Path]::GetFullPath($OutputDirectory)
$resolvedRepo = $repoRoot.TrimEnd('\') + '\'
if (-not $resolvedOutput.StartsWith($resolvedRepo, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Output directory must remain inside the PiuLink repository: $resolvedOutput"
}

if (Test-Path -LiteralPath $resolvedOutput) {
    Remove-Item -LiteralPath $resolvedOutput -Recurse -Force
}

$dotnet = 'C:\Program Files\dotnet\dotnet.exe'
if (-not (Test-Path -LiteralPath $dotnet)) {
    $dotnet = (Get-Command dotnet -ErrorAction Stop).Source
}

$selfContained = if ($DistributionMode -eq 'Standalone') { 'true' } else { 'false' }
& $dotnet publish (Join-Path $clientRoot 'src\PiuLink.Client\PiuLink.Client.csproj') `
    --configuration $Configuration `
    --runtime $Runtime `
    --self-contained $selfContained `
    --output $resolvedOutput `
    -p:PiuLinkQtEngineDirectory=$resolvedQtEngine `
    -p:PublishSingleFile=false `
    -p:DebugType=None `
    -p:DebugSymbols=false

if ($LASTEXITCODE -ne 0) {
    throw "PiuLink Client publish failed with exit code $LASTEXITCODE."
}

& $dotnet publish (Join-Path $clientRoot 'src\PiuLink.Client.Cli\PiuLink.Client.Cli.csproj') `
    --configuration $Configuration `
    --runtime $Runtime `
    --self-contained $selfContained `
    --output $resolvedOutput `
    -p:PublishSingleFile=false `
    -p:DebugType=None `
    -p:DebugSymbols=false
if ($LASTEXITCODE -ne 0) {
    throw "PiuLink Client CLI publish failed with exit code $LASTEXITCODE."
}

$rustTarget = switch ($Runtime) {
    'win-x64' { 'x86_64-pc-windows-msvc' }
    'win-arm64' { 'aarch64-pc-windows-msvc' }
    'win-x86' { 'i686-pc-windows-msvc' }
    default { throw "The Rust Client shell does not support runtime $Runtime." }
}
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (!$cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
$rustStage = Join-Path $repoRoot 'artifacts\windows-rust-shell-target'
$rustManifest = Join-Path $clientRoot 'rust-client\Cargo.toml'
& $cargo --config "target.$rustTarget.rustflags=['-C','target-feature=+crt-static']" `
    build --release --locked --manifest-path $rustManifest --target $rustTarget --target-dir $rustStage
if ($LASTEXITCODE) { throw "PiuLink Rust Client build failed with exit code $LASTEXITCODE." }
Copy-Item -LiteralPath (Join-Path $rustStage "$rustTarget\release\piulink-windows-client.exe") `
    -Destination (Join-Path $resolvedOutput 'PiuLink.Client.Rust.exe')
Copy-Item -LiteralPath (Join-Path $repoRoot 'assets\brand\exports\windows\piulink-host.ico') `
    -Destination (Join-Path $resolvedOutput 'PiuLink.ico')
& (Join-Path $clientRoot 'file-transfer\Build-FileTransfer.ps1') -OutputDirectory $resolvedOutput -Runtime $Runtime

# The self-contained runtime publishes its optional crash-dump helper by default.
# PiuLink Client does not invoke it.
$createDumpPath = Join-Path $resolvedOutput 'createdump.exe'
if (Test-Path -LiteralPath $createDumpPath) {
    Remove-Item -LiteralPath $createDumpPath -Force
}

if ($ChineseEnglishOnly) {
    $translationDirectory = Join-Path $resolvedOutput 'moonlight-qt\translations'
    if (Test-Path -LiteralPath $translationDirectory) {
        Get-ChildItem -LiteralPath $translationDirectory -Filter '*.qm' -File |
            Where-Object { $_.Name -notin @('qt_en.qm', 'qt_zh_CN.qm', 'qt_zh_TW.qm') } |
            Remove-Item -Force
    }
}

Write-Output "PiuLink Client $DistributionMode build published to $resolvedOutput"

if (-not $SkipArchive) {
    $modeSuffix = if ($DistributionMode -eq 'Compact') { '-compact' } else { '' }
    $projectXml = [xml][IO.File]::ReadAllText((Join-Path $clientRoot 'src\PiuLink.Client\PiuLink.Client.csproj'))
    $clientVersion = [string]$projectXml.Project.PropertyGroup.Version
    $archivePath = Join-Path (Split-Path -Parent $resolvedOutput) "PiuLink.Client-$clientVersion$modeSuffix-$Runtime.zip"
    $resolvedArchive = [IO.Path]::GetFullPath($archivePath)
    if (-not $resolvedArchive.StartsWith($resolvedRepo, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Archive path must remain inside the PiuLink repository: $resolvedArchive"
    }

    if (Test-Path -LiteralPath $resolvedArchive) {
        Remove-Item -LiteralPath $resolvedArchive -Force
    }

    Compress-Archive -Path (Join-Path $resolvedOutput '*') -DestinationPath $resolvedArchive -CompressionLevel Optimal
    Write-Output "Portable archive created at $resolvedArchive"
}
