[CmdletBinding()]
param([switch]$Inspect, [switch]$Uninstall, [switch]$ClearUserData)
$ErrorActionPreference = 'Stop'
$programs = [Environment]::GetFolderPath('ProgramFiles')
$local = [Environment]::GetFolderPath('LocalApplicationData')
function Get-RoleRoot($role) {
    $registered = (Get-ItemProperty -LiteralPath "HKLM:\Software\ATIPiu Labs\PiuLink $role" -ErrorAction SilentlyContinue).InstallLocation
    if ($registered) { return $registered.TrimEnd('\') }
    Join-Path $programs "ATIPiu Labs\PiuLink $role"
}
$hostRoot = Get-RoleRoot 'Host'
$clientRoot = Get-RoleRoot 'Client'
$serviceFiles = @{
    PiuLinkRustStream = @("$hostRoot\engine\piulink-stream-service.exe")
    SunshineService = @("$hostRoot\engine\tools\PiuLink.Engine.Service.exe","$hostRoot\engine\tools\sunshinesvc.exe")
}
$keys = @('HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*')

function Resolve-ServiceExecutablePath([string]$PathName) {
    if ([string]::IsNullOrWhiteSpace($PathName)) { return '' }
    $expanded = [Environment]::ExpandEnvironmentVariables($PathName.Trim())
    $exe = if ($expanded.StartsWith('"')) {
        if ($expanded -match '^"([^"]+)"') { $Matches[1].Trim() } else { $expanded.Trim('"').Trim() }
    } elseif ($expanded -match '(?i)^(.+?\.exe)(?:\s|$)') {
        $Matches[1].Trim()
    } else {
        ($expanded -split '\s+', 2)[0].Trim()
    }
    if ([string]::IsNullOrWhiteSpace($exe)) { return '' }
    try { [IO.Path]::GetFullPath($exe) } catch { $exe }
}

function Test-ExpectedServicePath([string]$ActualExePath, [string[]]$ExpectedPaths) {
    if ([string]::IsNullOrWhiteSpace($ActualExePath)) { return $false }
    foreach ($candidate in $ExpectedPaths) {
        $normCandidate = try { [IO.Path]::GetFullPath($candidate) } catch { $candidate }
        if ([string]::Equals($ActualExePath, $normCandidate, [StringComparison]::OrdinalIgnoreCase)) {
            return $true
        }
    }
    return $false
}

function Get-OwnedService([string]$Name) {
    foreach ($key in $serviceFiles.Keys) {
        if ($Name -and $key -ne $Name) { continue }
        $service = Get-CimInstance Win32_Service -Filter "Name='$key'"
        if ($service) {
            $exePath = Resolve-ServiceExecutablePath $service.PathName
            if (Test-ExpectedServicePath $exePath $serviceFiles[$key]) { $service }
        }
    }
}
function Assert-HostServiceOwnership {
    $modern = Get-CimInstance Win32_Service -Filter "Name='PiuLinkRustStream'"
    if ($modern -and !(Get-OwnedService 'PiuLinkRustStream')) {
        throw 'PiuLinkRustStream 指向其他安装位置，已停止清理。'
    }
    $legacy = Get-CimInstance Win32_Service -Filter "Name='SunshineService'"
    if (!$legacy -or (Get-OwnedService 'SunshineService')) { return }
    # Check the registered MSI component, including after the service itself was removed.
    $installer = New-Object -ComObject WindowsInstaller.Installer
    foreach ($item in $installer.ProductsEx('','',4)) {
        if ($item.InstallProperty('ProductName') -ne 'PiuLink Host' -or
            $item.InstallProperty('Publisher') -ne 'ATIPiu Labs') { continue }
        $component = $installer.ComponentPath($item.ProductCode(),'{39360C2C-30A1-4AE7-A9CD-D2EA4C2764B3}')
        if ($component -ne $serviceFiles.PiuLinkRustStream[0]) {
            throw '旧版 Host 与其他 SunshineService 共存，请先修复 Host 安装记录。'
        }
    }
}
function Get-OwnedProcesses {
    Get-CimInstance Win32_Process | Where-Object {
        $_.ExecutablePath -and ($_.ExecutablePath.StartsWith($hostRoot+'\',[StringComparison]::OrdinalIgnoreCase) -or
            $_.ExecutablePath.StartsWith($clientRoot+'\',[StringComparison]::OrdinalIgnoreCase))
    }
}
$runKeys = @(
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run'
)
$startupValueNames = @('PiuLinkHost','PiuLink Host','PiuLink','PiuLinkClient','PiuLink Client')
function Test-OwnedStartupCommand([string]$cmd) {
    if ([string]::IsNullOrWhiteSpace($cmd)) { return $false }
    $expected = @(
        """$hostRoot\PiuLink.Host.exe""",
        """$hostRoot\PiuLink.Host.exe"" --silent",
        """$hostRoot\PiuLink.Host.exe"" --sign-in",
        """$clientRoot\PiuLink.Client.Rust.exe""",
        """$clientRoot\PiuLink.Client.Rust.exe"" --silent"
    )
    if ($cmd -in $expected) { return $true }
    $cmd.IndexOf($hostRoot, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
        $cmd.IndexOf($clientRoot, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
        $cmd -match 'PiuLink\.Host\.exe|PiuLink\.Client(\.Rust)?\.exe'
}
function Get-OwnedScheduledTasks {
    try {
        @(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -like 'PiuLink*' })
    } catch {
        @()
    }
}
function Get-Startup {
    foreach ($rk in $runKeys) {
        $run = Get-ItemProperty -LiteralPath $rk -ErrorAction SilentlyContinue
        if (!$run) { continue }
        foreach ($name in $startupValueNames) {
            $prop = $run.PSObject.Properties[$name]
            if ($prop -and (Test-OwnedStartupCommand ([string]$prop.Value))) { return $true }
        }
    }
    return @(Get-OwnedScheduledTasks).Count -gt 0
}
function Invoke-Sc([string[]]$Arguments) {
    $params = @{ FilePath = "$env:SystemRoot\System32\sc.exe"; ArgumentList = $Arguments; WindowStyle = 'Hidden'; PassThru = $true; Wait = $true }
    if (!(Is-Elevated)) { $params.Verb = 'RunAs' }
    Start-Process @params
}
function Remove-StartupEntries {
    foreach ($name in $startupValueNames) {
        $run = Get-ItemProperty -LiteralPath $runKeys[0] -ErrorAction SilentlyContinue
        if ($run -and $run.PSObject.Properties[$name] -and (Test-OwnedStartupCommand ([string]$run.$name))) {
            Remove-ItemProperty -LiteralPath $runKeys[0] -Name $name -ErrorAction SilentlyContinue
        }
    }
    $machineCleanup = {
        param($keys, $names)
        foreach ($rk in $keys) {
            foreach ($n in $names) {
                Remove-ItemProperty -LiteralPath $rk -Name $n -ErrorAction SilentlyContinue
            }
        }
        Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -like 'PiuLink*' } | Unregister-ScheduledTask -Confirm:$false -ErrorAction SilentlyContinue
    }
    $needsMachine = @(Get-OwnedScheduledTasks).Count -gt 0
    if (!$needsMachine) {
        foreach ($rk in $runKeys[1..($runKeys.Length - 1)]) {
            $run = Get-ItemProperty -LiteralPath $rk -ErrorAction SilentlyContinue
            if (!$run) { continue }
            foreach ($name in $startupValueNames) {
                $prop = $run.PSObject.Properties[$name]
                if ($prop -and (Test-OwnedStartupCommand ([string]$prop.Value))) { $needsMachine = $true; break }
            }
        }
    }
    if ($needsMachine) {
        if (Is-Elevated) {
            & $machineCleanup $runKeys[1..($runKeys.Length - 1)] $startupValueNames
        } else {
            $shell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
            $cmd = "foreach(`$rk in 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run','HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run'){foreach(`$n in 'PiuLinkHost','PiuLink Host','PiuLink','PiuLinkClient','PiuLink Client'){Remove-ItemProperty -LiteralPath `$rk -Name `$n -ErrorAction SilentlyContinue}}; Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { `$_.TaskName -like 'PiuLink*' } | Unregister-ScheduledTask -Confirm:`$false -ErrorAction SilentlyContinue"
            $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
            $null = Start-Process -FilePath $shell -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand',$encoded -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        }
    }
}
function Get-Suite {
    Get-ItemProperty $keys -ErrorAction SilentlyContinue | Where-Object {
        $_.DisplayName -eq 'PiuLink Windows' -and $_.Publisher -eq 'ATIPiu Labs' -and
        $_.BundleUpgradeCode -contains '{F64CE4C2-4931-47CE-91CA-4E3760AA1CA5}'
    }
}
function Assert-PlainPath($path) {
    for ($node = [IO.Path]::GetFullPath($path); $node; $node = [IO.Path]::GetDirectoryName($node)) {
        $item = Get-Item -Force -LiteralPath $node -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "路径含有链接，已停止清理：$node" }
    }
}
function Remove-UserFolders {
    foreach ($relative in @(
        'ATIPiu Labs\PiuLink Host',
        'ATIPiu Labs\PiuLink Client',
        'PiuLink\RustHost',
        'PiuLink\RustAudioRecovery',
        'PiuLink\TerminalHistory',
        'PiuLink\DisplayRecovery',
        'PiuLink\GameStream',
        'PiuLink\Invitations',
        'PiuLink\Installers',
        'PiuLink\Updates',
        'PiuLink\send-queue',
        'PiuLink\default-stream-settings.json'
    )) {
        $path = [IO.Path]::GetFullPath((Join-Path $local $relative))
        if (!$path.StartsWith($local+'\',[StringComparison]::OrdinalIgnoreCase)) { throw '用户目录无效' }
        Assert-PlainPath $path
        if (!(Test-Path -LiteralPath $path)) { continue }
        $rootItem = Get-Item -Force -LiteralPath $path
        if ($rootItem.PSIsContainer) {
            $pending = New-Object 'System.Collections.Generic.Stack[string]'
            $pending.Push($path)
            while ($pending.Count) {
                foreach ($item in Get-ChildItem -Force -LiteralPath $pending.Pop()) {
                    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "文件夹含有链接，已保留：$relative" }
                    if ($item.PSIsContainer) { $pending.Push($item.FullName) }
                }
            }
            Remove-Item -LiteralPath $path -Recurse -Force
        } else {
            Remove-Item -LiteralPath $path -Force
        }
    }
    $piulinkRoot = [IO.Path]::GetFullPath((Join-Path $local 'PiuLink'))
    if ((Test-Path -LiteralPath $piulinkRoot) -and -not (Get-ChildItem -Force -LiteralPath $piulinkRoot -ErrorAction SilentlyContinue)) {
        Assert-PlainPath $piulinkRoot
        Remove-Item -LiteralPath $piulinkRoot -Force
    }
    foreach ($key in @('HKCU:\Software\ATIPiu Labs\PiuLink Host','HKCU:\Software\ATIPiu Labs\PiuLink Client')) {
        if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key -Recurse }
    }
}
# The elevated process resolves the receiver root from the MSI registration.
$receiverFirewallRules = {
    param([switch]$Remove, [string]$Root)
    $ErrorActionPreference = 'Stop'
    if (!$Root) {
        $Root = (Get-ItemProperty -LiteralPath 'HKLM:\Software\ATIPiu Labs\PiuLink Client' -ErrorAction SilentlyContinue).InstallLocation
        if (!$Root) { $Root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'ATIPiu Labs\PiuLink Client' }
    }
    $programs = @('PiuLink.Client.Rust.exe','PiuLink-Stream-Rust.exe','moonlight-qt\PiuLink-Stream.exe','moonlight-qt\PiuLink-Moonlight.exe',
                  'third_party\moonlight\PiuLink-Moonlight.exe') | ForEach-Object { Join-Path $root $_ }
    foreach ($rule in Get-NetFirewallRule -PolicyStore PersistentStore) {
        if ($rule.Direction -ne 'Inbound' -or $rule.Action -ne 'Allow' -or
            $rule.Name -notmatch '^(TCP|UDP) Query User\{[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\}(?<exe>.+)$') { continue }
        $exe = $Matches.exe
        if ($exe -notin $programs) { continue }
        $application = $rule | Get-NetFirewallApplicationFilter
        if ($application.Program -ne $exe) { continue }
        if ($Remove) { $rule | Remove-NetFirewallRule -Confirm:$false }
        else { $rule.Name }
    }
}
function Is-Elevated {
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}
function Remove-ReceiverFirewallRules {
    if (!@(& $receiverFirewallRules -Root $clientRoot).Count) { return }
    if (Is-Elevated) {
        & $receiverFirewallRules -Remove
    } else {
        # Resolve the registered location before MSI removes the registration.
        $shell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
        $command = '& {' + $receiverFirewallRules.ToString() + '} -Remove'
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
        $process = Start-Process -FilePath $shell -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand',$encoded -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        if ($process.ExitCode) { throw 'Windows 未能清除 PiuLink 的防火墙放行记录。请重试卸载与清理。' }
    }
}
function Get-Inventory {
    [pscustomobject]@{ Suite = @(Get-Suite).Count; Processes = @(Get-OwnedProcesses).Count
        Service = [bool](Get-OwnedService); Startup = [bool](Get-Startup)
        ReceiverFirewallRules = @(& $receiverFirewallRules -Root $clientRoot).Count
        EngineProgram = [bool]@('piulink-stream-host.exe','PiuLink.Engine.exe' | Where-Object { Test-Path -LiteralPath (Join-Path "$hostRoot\engine" $_) })
        HostProgram = Test-Path -LiteralPath "$hostRoot\PiuLink.Host.exe"
        ClientProgram = [bool]@('PiuLink.Client.Rust.exe','PiuLink-Stream-Rust.exe','PiuLink.Client.exe' |
            Where-Object { Test-Path -LiteralPath (Join-Path $clientRoot $_) }) }
}
function Remove-RegisteredRoles {
    # Windows Installer retains product registrations independently of the Apps list.
    $installer = New-Object -ComObject WindowsInstaller.Installer
    foreach ($item in $installer.ProductsEx('','',4)) {
        $name = $item.InstallProperty('ProductName')
        if ($name -notin 'PiuLink Host','PiuLink Client') { continue }
        if ($item.InstallProperty('Publisher') -ne 'ATIPiu Labs') { continue }
        if ($name -eq 'PiuLink Host') { Assert-HostServiceOwnership }
        $id = $item.ProductCode()
        $msi = Join-Path ([Environment]::SystemDirectory) 'msiexec.exe'
        $msiStart = @{ FilePath = $msi; ArgumentList = @('/x',$id,'/quiet','/norestart','MSIDISABLERMRESTART=1'); Wait = $true; PassThru = $true; WindowStyle = 'Hidden' }
        if (!(Is-Elevated)) { $msiStart.Verb = 'RunAs' }
        $result = Start-Process @msiStart
        if ($result.ExitCode -eq 3010) { throw 'Windows 要求重新启动。重启后请再次检查。' }
        if ($result.ExitCode -notin 0,1605) { throw "卸载 $name 失败（$($result.ExitCode)）。" }
    }
}
function Remove-Product {
    Assert-HostServiceOwnership
    $suites = @(Get-Suite)
    if ($suites.Count -gt 1) { throw '检测到多条安装记录，请先修复安装。' }
    Remove-ReceiverFirewallRules
    if ($suites.Count) {
        $bundle = $suites[0]
        $id = $bundle.PSChildName
        $version = [version]$bundle.DisplayVersion
        if ($id -notmatch '^\{[\da-f-]{36}\}$') { throw '安装记录无效。' }
        $cacheDir = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) "Package Cache\$id"
        $expected = $bundle.BundleCachePath
        if (!$expected -or !(Test-Path -LiteralPath $expected -PathType Leaf)) {
            $expected = Join-Path $cacheDir "PiuLink-Windows-$version-win-x64.exe"
        }
        $expectedParent = Split-Path -Parent $expected
        $expectedLeaf = Split-Path -Leaf $expected
        if ($expectedParent -ne $cacheDir -or $expectedLeaf -notmatch '^PiuLink-.*\.exe$') {
            throw '安装记录中的卸载程序路径异常，请用对应版本的 PiuLink 安装包修复后再卸载。'
        }
        Assert-PlainPath $expected
        if (!(Test-Path -LiteralPath $expected -PathType Leaf)) { throw '原卸载程序缺失。请用对应版本的 PiuLink 安装包修复，然后再卸载。' }
        $bundleStart = @{ FilePath = $expected; ArgumentList = @('/uninstall','/quiet','/norestart'); PassThru = $true; Wait = $true; WindowStyle = 'Hidden' }
        if (!(Is-Elevated)) { $bundleStart.Verb = 'RunAs' }
        $exitCode = (Start-Process @bundleStart).ExitCode
        if ($exitCode -notin 0,3010) { throw "Windows 卸载未完成（$exitCode）。" }
        if ($exitCode -eq 3010) { throw 'Windows 要求重新启动。重启后请再次检查。' }
    }
    Remove-RegisteredRoles
    foreach ($service in Get-OwnedService) {
        $serviceName = $service.Name
        # Clear SCM failure recovery before stopping so Windows does not auto-restart the service.
        $null = Invoke-Sc @('failure', $serviceName, 'reset=', '0', 'actions=', '')
        $null = Invoke-Sc @('failureflag', $serviceName, '0')
        $stopProc = Invoke-Sc @('stop', $serviceName)
        if ($stopProc.ExitCode -ne 0 -and $stopProc.ExitCode -notin 1060,1062) {
            throw "Windows 服务停止失败（$($stopProc.ExitCode)）。"
        }
        for ($i = 0; $i -lt 20; $i++) {
            $svcState = Get-CimInstance Win32_Service -Filter "Name='$serviceName'"
            if (!$svcState -or $svcState.State -eq 'Stopped') { break }
            Start-Sleep -Milliseconds 500
        }
        if (Get-OwnedService $serviceName) {
            $delProc = Invoke-Sc @('delete', $serviceName)
            if ($delProc.ExitCode -notin 0,1060,1072) {
                throw "Windows 服务清理失败（$($delProc.ExitCode)）。"
            }
        }
    }
    foreach ($record in Get-OwnedProcesses) {
        $process = Get-Process -Id $record.ProcessId -ErrorAction SilentlyContinue
        if ($process -and $process.Path -eq $record.ExecutablePath) { $process.Kill(); $process.WaitForExit(5000) | Out-Null }
    }
    Remove-StartupEntries
    $after = Get-Inventory
    if ($after.ReceiverFirewallRules) { throw '仍有 PiuLink 接收端防火墙放行记录，请重试卸载与清理。' }
    if ($after.Service -or $after.Processes -or $after.Startup -or $after.Suite -or $after.EngineProgram -or $after.HostProgram -or $after.ClientProgram) {
        throw '仍有 PiuLink 注册项或程序文件。若第三方卸载工具已删除安装记录，请用整合版安装包修复，然后再卸载。'
    }
    if ($ClearUserData) { Remove-UserFolders }
    $after
}
if ($Inspect) { Get-Inventory; return }
if ($Uninstall) { Remove-Product; return }
Add-Type -AssemblyName System.Windows.Forms
$ask = [Windows.Forms.MessageBox]::Show("将卸载 PiuLink 并检查后台服务、进程、开机启动项和防火墙放行记录。正在进行的远控会断开。继续吗？",'卸载与清理','OKCancel','Question','Button2')
if ($ask -ne 'OK') { return }
$data = [Windows.Forms.MessageBox]::Show("同时删除当前 Windows 用户的 PiuLink 设置、Host 配对/证书/密钥（RustHost）、历史日志、恢复记录和下载缓存？选择「否」可在重装后继续使用。",'清理个人数据','YesNoCancel','Question','Button2')
if ($data -eq 'Cancel') { return }
$ClearUserData = $data -eq 'Yes'
try { $null = Remove-Product; [void][Windows.Forms.MessageBox]::Show('已卸载。已检查 PiuLink 后台进程、服务、当前用户开机启动项及接收端防火墙放行记录。','PiuLink') }
catch { [void][Windows.Forms.MessageBox]::Show($_.Exception.Message,'清理未完成','OK','Warning'); exit 1 }
