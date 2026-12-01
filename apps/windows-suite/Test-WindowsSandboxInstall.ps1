$ErrorActionPreference = 'Stop'
if ($env:USERNAME -ne 'WDAGUtilityAccount' -or $PSScriptRoot -ine 'C:\PiuLinkQA\Input') {
    throw 'Run this check through the PiuLink Windows Sandbox configuration.'
}

$results = 'C:\PiuLinkQA\Results'
$report = [ordered]@{ Status = 'Starting'; Started = (Get-Date).ToString('o') }
$receipt = Join-Path $results 'install-result.json'

function Wait-RustWorker {
    $deadline = (Get-Date).AddSeconds(35)
    $url = 'http://127.0.0.1:47989/serverinfo'
    do {
        $service = Get-CimInstance Win32_Service -Filter "Name='PiuLinkRustStream'"
        if ($service.State -eq 'Running' -and $service.StartMode -eq 'Auto') {
            $worker = Get-CimInstance Win32_Process -Filter "Name='piulink-stream-host.exe'" |
                Where-Object { $_.ParentProcessId -eq $service.ProcessId } |
                Select-Object -First 1
            if ($worker) {
                try {
                    [xml]$response = (Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 2).Content
                    if ($response.root.state -eq 'SUNSHINE_SERVER_FREE' -and $response.root.currentgame -eq '0') {
                        return $worker.ProcessId
                    }
                } catch {
                    # The service may still be starting its worker and listener.
                }
            }
        }
        Start-Sleep -Milliseconds 500
    } until ((Get-Date) -ge $deadline)
    throw 'The automatic Rust service did not start an idle GameStream listener.'
}

try {
    $report | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding utf8
    $expected = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'suite-version.txt') -Raw).Trim()
    $bundle = Join-Path $PSScriptRoot 'PiuLink-Windows.exe'
    $log = Join-Path $results 'suite-install.log'
    $installation = Start-Process -FilePath $bundle -ArgumentList "-quiet -norestart -log $log" -WindowStyle Hidden -Wait -PassThru
    $report.InstallerExitCode = $installation.ExitCode
    if ($installation.ExitCode -notin 0, 3010) { throw "Suite installer exited $($installation.ExitCode)." }
    $report.GuestRestartRequired = $installation.ExitCode -eq 3010
    $paths = 'HKLM:/Software/Microsoft/Windows/CurrentVersion/Uninstall/*',
        'HKLM:/Software/WOW6432Node/Microsoft/Windows/CurrentVersion/Uninstall/*'
    $suite = @(Get-ItemProperty $paths -ErrorAction SilentlyContinue | Where-Object DisplayName -eq 'PiuLink Windows')
    if ($suite.Count -ne 1 -or $suite[0].DisplayVersion -ne $expected) { throw "Expected suite $expected." }
    $report.SuiteVersion = $suite[0].DisplayVersion
    $root = Join-Path $env:ProgramFiles 'ATIPiu Labs'
    foreach ($path in 'PiuLink Host/engine/piulink-stream-host.exe', 'PiuLink Client/moonlight-qt/PiuLink-Stream.exe') {
        if (!(Test-Path -LiteralPath (Join-Path $root $path) -PathType Leaf)) { throw "Missing installed component $path." }
    }
    if ((Get-Service -Name SunshineService -ErrorAction SilentlyContinue) -or
        (Test-Path -LiteralPath (Join-Path $root 'PiuLink Host/engine/sunshine.exe'))) {
        throw 'The clean installation deployed a legacy Sunshine executable or service.'
    }
    $report.FirstWorker = Wait-RustWorker
    Restart-Service -Name PiuLinkRustStream
    $report.RestartedWorker = Wait-RustWorker
    if ($report.FirstWorker -eq $report.RestartedWorker) { throw 'Service restart did not replace the worker.' }
    $report.Status = 'Passed'
} catch {
    $report.Status = 'Failed'
    $report.Error = $_.Exception.Message
    exit 1
} finally {
    $report.Completed = (Get-Date).ToString('o')
    $report | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding utf8
}
