param([string]$Source)

$ErrorActionPreference = 'Stop'
if ($env:USERNAME -cne 'WDAGUtilityAccount' -or
    !$PSScriptRoot.Equals('C:\PiuLinkQA\Input\hdr-oracle', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Run this fixture only in Windows Sandbox from C:\PiuLinkQA\Input\hdr-oracle.'
}
if (!$Source) {
    Add-Type -AssemblyName System.Windows.Forms
    $Source = [Windows.Forms.Screen]::PrimaryScreen.DeviceName
}
$results = 'C:\PiuLinkQA\Results'
$trace = Join-Path $results 'hdr-sunshine-oracle.jsonl'
$status = Join-Path $results 'hdr-sunshine-oracle-status.json'
$exe = Join-Path $PSScriptRoot 'piulink-hdr-oracle.exe'
& $exe $Source | Tee-Object -FilePath $trace
$exitCode = $LASTEXITCODE
[ordered]@{
    ExitCode = $exitCode
    Source = $Source
    Trace = $trace
    Completed = [DateTimeOffset]::Now
} | ConvertTo-Json | Set-Content -LiteralPath $status -Encoding utf8
exit $exitCode
