[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RustHost,
    [string]$RustService,
    [string]$RustDesktopCapture,
    [string]$ViGEmBusInstaller,
    [Parameter(Mandatory)][string]$Ffmpeg,
    [Parameter(Mandatory)][string]$Dumpbin,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$codecSource = Split-Path (Resolve-Path -LiteralPath $Ffmpeg)
$dump = (Resolve-Path -LiteralPath $Dumpbin).Path
if (Test-Path -LiteralPath $Destination) { throw 'Select a new staging directory.' }
if ($ViGEmBusInstaller) {
    $installer = (Resolve-Path -LiteralPath $ViGEmBusInstaller).Path
    $expected = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'vigembus-installer.sha256') -Raw).Trim()
    if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $expected) {
        throw 'ViGEmBus installer SHA-256 does not match the pinned release.'
    }
    if ((Get-AuthenticodeSignature -LiteralPath $installer).Status -ne 'Valid') {
        throw 'ViGEmBus installer Authenticode signature could not be verified.'
    }
    $scripts = New-Item -ItemType Directory -Path (Join-Path $Destination 'scripts')
    Copy-Item -LiteralPath $installer -Destination (Join-Path $scripts.FullName 'vigembus_installer.exe')
}
$codecDir = New-Item -ItemType Directory -Path (Join-Path $Destination 'codecs')
Copy-Item -LiteralPath $RustHost -Destination (Join-Path $Destination 'piulink-stream-host.exe')
if (!$RustDesktopCapture) { $RustDesktopCapture = Join-Path (Split-Path (Resolve-Path $RustHost)) 'piulink-dxgi-sdr.exe' }
Copy-Item -LiteralPath $RustDesktopCapture -Destination $codecDir.FullName
if ($RustService) {
    Copy-Item -LiteralPath $RustService -Destination (Join-Path $Destination 'piulink-stream-service.exe')
}
New-Item -ItemType File -Path (Join-Path $Destination 'piulink-device-access.required') | Out-Null
$pending = [Collections.Generic.Queue[string]]::new()
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
$pending.Enqueue('ffmpeg.exe')
$pending.Enqueue('opus.dll')
while ($pending.Count) {
    $name = $pending.Dequeue()
    if (!$seen.Add($name)) { continue }
    $source = Join-Path $codecSource $name
    Copy-Item -LiteralPath $source -Destination $codecDir.FullName
    $imports = & $dump /nologo /dependents $source
    if ($LASTEXITCODE) { throw "Cannot inspect $name." }
    foreach ($line in $imports) {
        if ($line -notmatch '^\s+([\w.+-]+\.dll)\s*$') { continue }
        $dll = $Matches[1]
        if ($dll -match '^(api-ms-|ext-ms-)') { continue }
        if (Test-Path -LiteralPath (Join-Path $codecSource $dll) -PathType Leaf) { $pending.Enqueue($dll) }
        elseif (!(Test-Path -LiteralPath (Join-Path ([Environment]::SystemDirectory) $dll) -PathType Leaf)) {
            throw "Missing dependency $dll for $name."
        }
    }
}
$originalPath = $env:PATH
try {
    $env:PATH = [Environment]::SystemDirectory
    & (Join-Path $codecDir.FullName 'ffmpeg.exe') -hide_banner -v error -f lavfi -i color=size=128x72 -frames:v 1 -c:v libx264 -f null -
    if ($LASTEXITCODE) { throw 'Staged FFmpeg failed to encode with a system-only PATH.' }
} finally { $env:PATH = $originalPath }
Write-Output "Staged Rust Host and $($seen.Count) local codec files."
