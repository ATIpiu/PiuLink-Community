[CmdletBinding()]
param(
    [switch]$Build,
    [switch]$Tests,
    [switch]$Android,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release'
)
$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
function Invoke-DotNet([string[]]$Arguments) {
    & dotnet @Arguments
    if ($LASTEXITCODE -ne 0) { throw "dotnet failed ($LASTEXITCODE): $($Arguments -join ' ')" }
}
Push-Location $repo
try {
    foreach ($path in @('apps/macos-client/installers/Build-Mac.ps1', 'apps/windows-host/rust-host/Cargo.toml', 'crates/piulink-host-core/Cargo.toml', 'docs/README.md')) {
        if (!(Test-Path -LiteralPath $path)) { throw "Missing maintained entry: $path" }
    }
    Write-Output "PASS structure: pure-Rust workspace entries verified."
    $documents = @(Get-Item -LiteralPath (Join-Path $repo 'README.md')) +
        @(Get-ChildItem -LiteralPath (Join-Path $repo 'docs') -Filter '*.md' -File -Recurse)
    foreach ($document in $documents) {
        $body = [regex]::Replace([IO.File]::ReadAllText($document.FullName), '(?ms)^```.*?^```[^\r\n]*', '')
        foreach ($link in [regex]::Matches($body, '\]\(([^\s\)]+)\)')) {
            $target = $link.Groups[1].Value
            if ($target -match '^([a-zA-Z]+:|/|#)') { continue }
            $path = ($target -split '#', 2)[0]
            if ($path -match '(^|[/\\])apps[/\\]harmony-client([/\\]|$)') { continue }
            $resolved = Join-Path $document.DirectoryName $path
            if (!(Test-Path -LiteralPath $resolved)) { throw "Broken documentation link in $($document.FullName): $target" }
        }
    }
    Write-Output "PASS documentation: $($documents.Count) entry/index documents and relative link targets."
    & (Join-Path $PSScriptRoot 'Check-Architecture.ps1') -RepoRoot $repo
    if ($LASTEXITCODE) { throw "Check-Architecture.ps1 failed with exit code $LASTEXITCODE." }
    if ($Build) {
        & cargo check --manifest-path (Join-Path $repo 'apps/windows-host/rust-host/Cargo.toml')
        if ($LASTEXITCODE -ne 0) { throw "cargo check failed ($LASTEXITCODE)" }
    }
    if ($Tests) {
        & cargo test --manifest-path (Join-Path $repo 'crates/piulink-host-core/Cargo.toml')
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed ($LASTEXITCODE)" }
    }
    if ($Android) {
        $androidRoot = Join-Path $repo 'piulink-android'
        if (!(Test-Path -LiteralPath (Join-Path $androidRoot 'gradlew.bat'))) { throw 'The independent piulink-android checkout is missing.' }
        Push-Location $androidRoot
        try {
            $wrapper = if ($IsWindows) { './gradlew.bat' } else { './gradlew' }
            & $wrapper :app:verifyReleaseSigningConfiguration :app:testNonRootReleaseUnitTest :app:lintNonRootRelease :app:assembleNonRootRelease --console=plain
            if ($LASTEXITCODE -ne 0) { throw "Android verification failed ($LASTEXITCODE)." }
        } finally { Pop-Location }
    }
} finally { Pop-Location }
