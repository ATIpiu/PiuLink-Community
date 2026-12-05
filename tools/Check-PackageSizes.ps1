[CmdletBinding()]
param(
    [string]$ChannelsFile = (Join-Path (Split-Path -Parent $PSScriptRoot) 'updates\channels.json'),
    [string]$StageDirectory
)

$ErrorActionPreference = 'Stop'

# SoftMb marks the post-slimming target; HardMb blocks pathological regressions.
$budgets = [ordered]@{
    'win-suite'            = @{ SoftMb = 100.0; HardMb = 135.0 }
    'android-client'       = @{ SoftMb = 30.0;  HardMb = 38.0 }
    'android-arm64'        = @{ SoftMb = 10.0;  HardMb = 15.0 }
    'mac-arm64'            = @{ SoftMb = 75.0;  HardMb = 125.0 }
    'mac-x64'              = @{ SoftMb = 80.0;  HardMb = 130.0 }
    'ios-client'           = @{ SoftMb = 7.0;   HardMb = 12.0 }
    'harmony-client'       = @{ SoftMb = 32.0;  HardMb = 45.0 }
    'linux-arm64'          = @{ SoftMb = 34.0;  HardMb = 45.0 }
    'linux-arm64-portable' = @{ SoftMb = 42.0;  HardMb = 55.0 }
    'linux-x64'            = @{ SoftMb = 36.0;  HardMb = 48.0 }
    'linux-x64-portable'   = @{ SoftMb = 44.0;  HardMb = 58.0 }
    'linux-host'           = @{ SoftMb = 4.0;   HardMb = 8.0 }
}

if (!(Test-Path -LiteralPath $ChannelsFile -PathType Leaf)) {
    throw "Missing channels manifest: $ChannelsFile"
}

$channels = Get-Content -LiteralPath $ChannelsFile -Raw | ConvertFrom-Json
$failed = @()

foreach ($channel in $budgets.Keys) {
    $entry = $channels.$channel
    if ($null -eq $entry) { continue }
    $bytes = [double]$entry.bytes
    $source = 'channels.json'
    if ($StageDirectory -and $entry.name) {
        $localFile = Join-Path $StageDirectory $entry.name
        if (Test-Path -LiteralPath $localFile -PathType Leaf) {
            $bytes = [double](Get-Item -LiteralPath $localFile).Length
            $source = 'stage'
        }
    }
    $mb = [math]::Round($bytes / 1MB, 2)
    $soft = $budgets[$channel].SoftMb
    $hard = $budgets[$channel].HardMb
    $state = if ($mb -gt $hard) { 'FAIL' } elseif ($mb -gt $soft) { 'WARN(above-slimming-target)' } else { 'OK' }
    if ($mb -gt $hard) { $failed += "${channel}: ${mb} MiB > hard cap ${hard} MiB" }
    Write-Output ("{0,-22} {1,8:N2} MiB  [soft {2,6:N1} / hard {3,6:N1}]  {4} ({5} {6})" -f $channel, $mb, $soft, $hard, $state, $entry.version, $source)
}

if ($failed.Count -gt 0) {
    throw ("Package size hard budget exceeded:`n" + ($failed -join "`n"))
}
Write-Output 'PASS package size budgets checked.'
