[CmdletBinding()]
param(
    [string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$tunnelRoot = [IO.Path]::GetFullPath($PSScriptRoot)
$repoRoot = [IO.Path]::GetFullPath((Join-Path $tunnelRoot '..\..\..'))
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    $OutputDirectory = Join-Path $repoRoot 'work\direct-tunnel-build'
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }

$stage = Join-Path $repoRoot 'work\rust-tunnel-target'
& $cargo build --release --locked --manifest-path (Join-Path $tunnelRoot 'Cargo.toml') --bin piulink-direct --target-dir $stage
if ($LASTEXITCODE -ne 0) {
    throw "Rust piulink-direct build failed ($LASTEXITCODE)."
}

$exeName = if ($IsWindows -or $env:OS -eq 'Windows_NT') { 'piulink-direct.exe' } else { 'piulink-direct' }
Copy-Item -LiteralPath (Join-Path $stage "release\$exeName") -Destination (Join-Path $OutputDirectory $exeName) -Force
