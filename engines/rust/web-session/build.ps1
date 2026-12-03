[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutputBinary
)
$ErrorActionPreference = 'Stop'
$crateRoot = [IO.Path]::GetFullPath($PSScriptRoot)
$repoRoot = [IO.Path]::GetFullPath((Join-Path $crateRoot '..\..\..'))
$outDir = Split-Path -Parent ([IO.Path]::GetFullPath($OutputBinary))
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }

$stage = Join-Path $repoRoot 'work\rust-web-host-target'
& $cargo build --release --locked --manifest-path (Join-Path $crateRoot 'Cargo.toml') --bin piulink-web-host --target-dir $stage
if ($LASTEXITCODE -ne 0) {
    throw "Rust piulink-web-host build failed ($LASTEXITCODE)."
}

Copy-Item -LiteralPath (Join-Path $stage 'release\piulink-web-host.exe') -Destination $OutputBinary -Force
