$ErrorActionPreference='Stop'
if($env:USERNAME -cne 'WDAGUtilityAccount'){throw 'Windows Sandbox interactive account required'}
$principal=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if(!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Guest test requires admin'}
$results='C:/PiuLinkQA/Results'
$vendor=Join-Path ([Environment]::GetFolderPath('CommonProgramFilesX86')) 'Steam/drivers/Windows10/x64'
$files=@('SteamStreamingSpeakers.inf','SteamStreamingSpeakers.sys','steamstreamingspeakers.cat')
$exe=Join-Path $PSScriptRoot 'audio-tests.exe'
$env:LOCALAPPDATA=Join-Path $env:TEMP ('PiuLink-Steam-Test-'+[guid]::NewGuid())
$null=New-Item -ItemType Directory -Force $env:LOCALAPPDATA
function Get-SpeakerPackage {
    @(Get-WindowsDriver -Online | Where-Object { [IO.Path]::GetFileName($_.OriginalFileName) -ieq 'SteamStreamingSpeakers.inf' } | ForEach-Object { $_.Driver })
}
function Get-SpeakerDevice {
    @(Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue | Where-Object {$_.InstanceId -like 'ROOT\STEAMSTREAMINGSPEAKERS\*'}|ForEach-Object {$_.InstanceId})
}
function Invoke-Factory([string]$mode) {
    $env:PIULINK_QA_STEAM_FACTORY=$mode
    $test='audio_route::recovery_tests::sandbox_steam_speaker_factory_and_role_readback'
    $p=Start-Process -WindowStyle Hidden -FilePath $exe -ArgumentList "--ignored --exact $test --nocapture" -Wait -PassThru -RedirectStandardOutput "$results/steam-factory-$mode.log" -RedirectStandardError "$results/steam-factory-$mode-stderr.log"
    if($p.ExitCode -ne 0){throw "Factory $mode exited $($p.ExitCode)"}
}
$original=@(Get-SpeakerPackage)
$devices=@(Get-SpeakerDevice)
$report=[ordered]@{BaselinePackages=$original;BaselineDevices=$devices;SourcePath=$vendor;TestSha256=(Get-FileHash $exe).Hash;Stages=@();NewPackages=@();FinalPackages=@();FinalDevices=@();Passed=$false}
$created=@()
try {
    if($original.Count -or $devices.Count -or @($files | Where-Object {Test-Path (Join-Path $vendor $_)}).Count){throw 'Existing vendor state belongs to a prior installation; kept it intact'}
    Invoke-Factory 'absent'
    if(@(Get-SpeakerPackage).Count){throw 'Empty package path changed driver store'}
    $report.Stages+='absent'
    $null=New-Item -ItemType Directory -Force $vendor
    foreach($name in $files){
        $dest=Join-Path $vendor $name
        [IO.File]::Copy((Join-Path (Join-Path $PSScriptRoot 'valve-package') $name),$dest,$false)
        $created+=$dest
    }
    Invoke-Factory 'disabled'
    if(@(Get-SpeakerPackage).Count){throw 'Disabled config changed driver store'}
    $report.Stages+='disabled'
    $sys=Join-Path $vendor 'SteamStreamingSpeakers.sys'
    $bytes=[IO.File]::ReadAllBytes($sys)
    $bytes[0]=$bytes[0] -bxor 1
    [IO.File]::WriteAllBytes($sys,$bytes)
    try {
        Invoke-Factory 'tampered'
        if(@(Get-SpeakerPackage).Count -or ((Get-Content "$results/steam-factory-tampered-stderr.log" -Raw) -notmatch 'catalog verification failed')){throw 'Untrusted driver reached the installation path'}
        $report.Stages+='tampered'
    } finally {
        [IO.File]::Copy((Join-Path (Join-Path $PSScriptRoot 'valve-package') 'SteamStreamingSpeakers.sys'),$sys,$true)
    }
    Invoke-Factory 'enabled'
    $report.Stages+='enabled'
    $report.NewPackages=@(Get-SpeakerPackage)
    $report.InstalledDevices=@(Get-SpeakerDevice)
    if($report.NewPackages.Count -ne 1){throw 'Expected exactly one newly staged Steam speaker package'}
    $subject=@(Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue |Where-Object {$_.InstanceId -like 'ROOT\STEAMSTREAMINGSPEAKERS\*'} |Select-Object -First 1)
    if($subject.Count){
        $report.BoundDevice=@(Get-PnpDeviceProperty -InstanceId $subject[0].InstanceId -KeyName DEVPKEY_Device_DriverInfPath,DEVPKEY_Device_Service,DEVPKEY_Device_IsPresent -ErrorAction SilentlyContinue |Select-Object KeyName,Data)
    }
    Invoke-Factory 'repeat'
    $report.Stages+='repeat'
    $trace=Get-Content "$results/steam-factory-repeat-stderr.log" -Raw
    if($trace -match 'Windows accepted|installation:' -or $trace -notmatch 'matching Steam speaker driver already bound'){throw 'Already-bound driver did not skip Windows installation'}
    if((@(Get-SpeakerPackage) -join ',') -cne ($report.NewPackages -join ',')){throw 'Repeat acquisition changed the installed package'}
    $report.Passed=$true
} catch {
    $report.Error=$_.Exception.Message
} finally {
    if(!$original.Count -and !$devices.Count -and $created.Count){
        foreach($oem in @(Get-SpeakerPackage)){
            if($oem -notmatch '^oem\d+\.inf$'){throw 'Unexpected published OEM identifier'}
            & pnputil.exe /delete-driver $oem /uninstall *> "$results/steam-driver-cleanup.log"
            if($LASTEXITCODE){$report.Passed=$false;$report.CleanupError="PnPUtil exit $LASTEXITCODE"}
        }
    }
    foreach($dest in $created){Remove-Item -LiteralPath $dest}
    $report.FinalPackages=@(Get-SpeakerPackage)
    $report.FinalDevices=@(Get-SpeakerDevice)
    if(($report.FinalPackages -join ',') -cne ($original -join ',') -or ($report.FinalDevices -join ',') -cne ($devices -join ',')){$report.Passed=$false}
    $report|ConvertTo-Json -Depth 4 |Set-Content "$results/steam-driver-lifecycle.json" -Encoding utf8
}
if(!$report.Passed){exit 1}
