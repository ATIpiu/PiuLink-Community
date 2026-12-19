param(
    [ValidateSet('osx-arm64', 'osx-x64')][string[]]$Runtime = @('osx-arm64', 'osx-x64'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../../../artifacts/macos-0.1.0')
)
$ErrorActionPreference = 'Stop'
$outputRoot = [IO.Path]::GetFullPath($OutputDirectory)
if (-not $IsMacOS) {
    throw 'The pure-Rust macOS bundle must be built on macOS via apps/macos-client/installers/build-bundle.py.'
}
$runtimeArguments = foreach ($rid in $Runtime) { '--runtime'; $rid }
$runtimeArguments += '--pure-rust'
& python3 (Join-Path $PSScriptRoot 'build-bundle.py') $outputRoot @runtimeArguments
if ($LASTEXITCODE) { throw 'Integrated macOS build failed.' }
