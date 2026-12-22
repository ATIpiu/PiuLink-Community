[CmdletBinding()]
param(
    [string]$SigningConfiguration = (Join-Path $PSScriptRoot '..\keystore.properties'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\..\artifacts\android-direct')
)

$ErrorActionPreference = 'Stop'
$androidRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$repoRoot = [IO.Path]::GetFullPath((Join-Path $androidRoot '..'))
$resolvedOutput = [IO.Path]::GetFullPath($OutputDirectory)
$resolvedRepo = $repoRoot.TrimEnd('\') + '\'
if (-not $resolvedOutput.StartsWith($resolvedRepo, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Output directory must remain inside the PiuLink repository: $resolvedOutput"
}

$resolvedSigningConfiguration = [IO.Path]::GetFullPath($SigningConfiguration)
if (-not (Test-Path -LiteralPath $resolvedSigningConfiguration)) {
    throw "Android signing configuration does not exist: $resolvedSigningConfiguration"
}
$signing = if ([IO.Path]::GetExtension($resolvedSigningConfiguration) -ieq '.json') {
    Get-Content -LiteralPath $resolvedSigningConfiguration -Raw | ConvertFrom-Json
}
else {
    $properties = @{}
    foreach ($line in Get-Content -LiteralPath $resolvedSigningConfiguration) {
        if ($line -match '^\s*([^#!][^=]*)=(.*)$') {
            $properties[$Matches[1].Trim()] = $Matches[2].Trim()
        }
    }
    [pscustomobject]@{
        storeFile = $properties['piulinkUploadStoreFile']
        storePassword = $properties['piulinkUploadStorePassword']
        keyAlias = $properties['piulinkUploadKeyAlias']
        keyPassword = $properties['piulinkUploadKeyPassword']
    }
}
foreach ($requiredProperty in @('storeFile', 'storePassword', 'keyAlias', 'keyPassword')) {
    if ([string]::IsNullOrWhiteSpace($signing.$requiredProperty)) {
        throw "Android signing configuration is missing $requiredProperty."
    }
}
$resolvedStoreFile = if ([IO.Path]::IsPathRooted($signing.storeFile)) {
    [IO.Path]::GetFullPath($signing.storeFile)
}
else {
    [IO.Path]::GetFullPath((Join-Path $androidRoot $signing.storeFile))
}
if (-not (Test-Path -LiteralPath $resolvedStoreFile)) {
    throw "Android keystore does not exist: $resolvedStoreFile"
}

$previousStoreFile = $env:PIULINK_UPLOAD_STORE_FILE
$previousStorePassword = $env:PIULINK_UPLOAD_STORE_PASSWORD
$previousAlias = $env:PIULINK_UPLOAD_KEY_ALIAS
$previousKeyPassword = $env:PIULINK_UPLOAD_KEY_PASSWORD
try {
    $env:PIULINK_UPLOAD_STORE_FILE = $resolvedStoreFile
    $env:PIULINK_UPLOAD_STORE_PASSWORD = $signing.storePassword
    $env:PIULINK_UPLOAD_KEY_ALIAS = $signing.keyAlias
    $env:PIULINK_UPLOAD_KEY_PASSWORD = $signing.keyPassword

    Push-Location $androidRoot
    try {
        & (Join-Path $androidRoot 'gradlew.bat') :app:assembleNonRootRelease `
            -PpiulinkAbi=arm64-v8a `
            --no-daemon
        if ($LASTEXITCODE -ne 0) {
            throw "Android compact Release build failed with exit code $LASTEXITCODE."
        }
    }
    finally {
        Pop-Location
    }
}
finally {
    $env:PIULINK_UPLOAD_STORE_FILE = $previousStoreFile
    $env:PIULINK_UPLOAD_STORE_PASSWORD = $previousStorePassword
    $env:PIULINK_UPLOAD_KEY_ALIAS = $previousAlias
    $env:PIULINK_UPLOAD_KEY_PASSWORD = $previousKeyPassword
}

$releaseDirectory = Join-Path $androidRoot 'app\build\outputs\apk\nonRoot\release'
$metadata = Get-Content -LiteralPath "$releaseDirectory/output-metadata.json" -Raw | ConvertFrom-Json
$builtApk = Join-Path $releaseDirectory $metadata.elements[0].outputFile
$verified = & "$repoRoot/tools/Get-VerifiedAndroidRelease.ps1" -ApkPath $builtApk -Architecture arm64-v8a
New-Item -ItemType Directory -Path $resolvedOutput -Force | Out-Null
$destination = Join-Path $resolvedOutput $verified.Name
Copy-Item -LiteralPath $builtApk -Destination $destination -Force
Write-Output "Compact signed Android APK created at $destination"
