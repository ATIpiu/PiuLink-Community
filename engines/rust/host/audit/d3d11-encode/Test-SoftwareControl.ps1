[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Sdk,
    [Parameter(Mandatory)][string]$Runtime,
    [Parameter(Mandatory)][string]$Gcc,
    [Parameter(Mandatory)][string]$Ffmpeg,
    [Parameter(Mandatory)][string]$Output,
    [string]$Cargo = 'cargo',
    [switch]$ExpectMissingHardware
)
$ErrorActionPreference = 'Stop'
$Sdk = (Resolve-Path -LiteralPath $Sdk).Path
$Runtime = (Resolve-Path -LiteralPath $Runtime).Path
$Gcc = (Resolve-Path -LiteralPath $Gcc).Path
$Ffmpeg = (Resolve-Path -LiteralPath $Ffmpeg).Path
if (Test-Path -LiteralPath $Output) { throw 'Choose a fresh audit output directory.' }
$destination = (New-Item -ItemType Directory -Path $Output).FullName
$oldPath = $env:Path
$oldSdk = $env:PIULINK_FRAME_PROBE_SDK
$oldCc = $env:PIULINK_FRAME_PROBE_CC
Push-Location -LiteralPath $PSScriptRoot
try {
    $env:PIULINK_FRAME_PROBE_SDK = $Sdk
    $env:PIULINK_FRAME_PROBE_CC = $Gcc
    $target = Join-Path $destination 'cargo'
    & $Cargo build --offline --locked --release --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'The AVCodec worker failed to build.' }
    $probe = Join-Path $target 'release/piulink-d3d11-frame-probe.exe'
    $env:Path = "$Runtime;" + [Environment]::SystemDirectory
    $inventory = @(& $probe --inventory)
    if ($LASTEXITCODE -ne 0) { throw 'The AVCodec runtime ABI did not match the SDK.' }
    $bitstream = Join-Path $destination 'software.h264'
    $ErrorActionPreference = 'Continue'
    $control = & $probe --encode software $bitstream 2> (Join-Path $destination 'libx264.log')
    $result = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($result -ne 0 -or $control -cne 'status=encoded backend=software packets=8 drain_packets=5 idr_pts=0,4 size=320x240 fps=30') {
        throw "Software H.264 control failed. Exit $result."
    }
    $unavailable = @()
    if ($ExpectMissingHardware) {
        foreach ($backend in @('d3d11-amf', 'd3d11-qsv')) {
            $rejected = Join-Path $destination "$backend.h264"
            $line = & $probe --encode $backend $rejected 0
            if ($LASTEXITCODE -ne 2 -or $line -cne "status=unavailable backend=$backend reason=EncoderNotBuilt" -or
                (Test-Path -LiteralPath $rejected)) { throw "Unexpected unavailable outcome for $backend." }
            $unavailable += $line
        }
    }
    $env:Path = (Split-Path -Parent $Ffmpeg) + ';' + [Environment]::SystemDirectory
    $decoded = Join-Path $destination 'software.yuv'
    & $Ffmpeg -v error -nostdin -hwaccel none -f h264 -i $bitstream -pix_fmt yuv420p -f rawvideo $decoded
    if ($LASTEXITCODE -ne 0) { throw 'Software H.264 decode failed.' }
    $bytes = [IO.File]::ReadAllBytes($decoded)
    $frameSize = 320 * 240 * 3 / 2
    $expected = @(32, 32, 208, 208, 32, 32, 208, 208)
    if ($bytes.Length -ne $frameSize * $expected.Count) { throw 'Incorrect count of decoded frames.' }
    $luma = @(for ($i = 0; $i -lt $expected.Count; $i++) {
        [int]$bytes[$i * $frameSize + 120 * 320 + 160]
    })
    if (Compare-Object $expected $luma -SyncWindow 0) { throw 'Decoded luma did not match input.' }
    [ordered]@{
        Status = 'Passed'
        Inventory = $inventory
        Encoding = $control
        DecodedLuma = $luma
        ExpectedUnavailable = $unavailable
        WorkerSha256 = (Get-FileHash -LiteralPath $probe).Hash
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $destination 'verification.json') -Encoding utf8
    Write-Output "$destination\verification.json"
} finally {
    Pop-Location
    $env:Path = $oldPath
    $env:PIULINK_FRAME_PROBE_SDK = $oldSdk
    $env:PIULINK_FRAME_PROBE_CC = $oldCc
}
