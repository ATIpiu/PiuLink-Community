[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Record,
    [Parameter(Mandatory)][string]$AlternateName
)
$ErrorActionPreference='Stop'
Get-ChildItem "$env:ProgramFiles/ATIPiu Labs/PiuLink Host/NAudio*.dll" | ForEach-Object { [Reflection.Assembly]::LoadFrom($_.FullName) | Out-Null }
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class AudioSwitchTest {
    [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IPolicyConfig {
      void GetMixFormat(); void GetDeviceFormat(); void ResetDeviceFormat(); void SetDeviceFormat();
      void GetProcessingPeriod(); void SetProcessingPeriod(); void GetShareMode(); void SetShareMode(); void GetPropertyValue(); void SetPropertyValue();
      [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, int role);
    }
    public static void Select(string id, int role) {
      var policy=(IPolicyConfig)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")));
      try { Marshal.ThrowExceptionForHR(policy.SetDefaultEndpoint(id,role)); } finally { Marshal.ReleaseComObject(policy); }
    }
}
"@
$en = [NAudio.CoreAudioApi.MMDeviceEnumerator]::new()
function Get-OutputRoles {
    foreach ($role in 0, 1, 2) {
        $device = $en.GetDefaultAudioEndpoint('Render', $role)
        try { $device.ID } finally { $device.Dispose() }
    }
}
function Play-Tone([string]$Id, [int]$Frequency, [bool]$Right) {
    $device = $en.GetDevice($Id)
    $play = [NAudio.Wave.WasapiOut]::new($device, [NAudio.CoreAudioApi.AudioClientShareMode]::Shared, $false, 40)
    try {
        $signal = [NAudio.Wave.SampleProviders.SignalGenerator]::new(48000, 1)
        $signal.Type = 'Sin'
        $signal.Gain = 0.065
        $signal.Frequency = $Frequency
        $stereo = [NAudio.Wave.SampleProviders.MonoToStereoSampleProvider]::new($signal)
        $stereo.LeftVolume = [int](!$Right)
        $stereo.RightVolume = [int]$Right
        $clip = [NAudio.Wave.SampleProviders.OffsetSampleProvider]::new($stereo)
        $clip.Take = [TimeSpan]::FromSeconds(1)
        $play.Init([NAudio.Wave.SampleProviders.SampleToWaveProvider]::new($clip))
        $play.Play()
        $limit = [DateTime]::UtcNow.AddSeconds(6)
        while ($play.PlaybackState -eq 'Playing') {
            if ([DateTime]::UtcNow -ge $limit) { throw 'Test playback timed out' }
            Start-Sleep -Milliseconds 30
        }
    } finally {
        $play.Dispose()
        $device.Dispose()
    }
}
try {
    $original = @(Get-OutputRoles)
    $alt = $en.EnumerateAudioEndPoints('Render', 'Active') |
        Where-Object FriendlyName -eq $AlternateName | Select-Object -First 1
    if (!$alt -or $alt.ID -eq $original[0]) { throw 'Distinct alternate audio endpoint unavailable' }
    $recordData = [ordered]@{ before = $original; alternate = $alt.ID; restored = $false }
    $recordData | ConvertTo-Json | Set-Content -LiteralPath $Record
    try {
        Play-Tone $original[0] 719 $false
        [AudioSwitchTest]::Select($alt.ID, 0)
        if ((Get-OutputRoles)[0] -ne $alt.ID) { throw 'Default console output did not switch' }
        Start-Sleep -Milliseconds 350
        Play-Tone $alt.ID 997 $true
    } finally {
        # Windows can couple the Console and Multimedia roles.
        $after = @(Get-OutputRoles)
        foreach ($role in 0, 1, 2) {
            if ($original[$role] -ne $after[$role] -and $after[$role] -eq $alt.ID) {
                [AudioSwitchTest]::Select($original[$role], $role)
            }
        }
        $restored = @(Get-OutputRoles)
        $recordData.after = $restored
        $recordData.restored = ($original -join '|') -eq ($restored -join '|')
        $recordData | ConvertTo-Json | Set-Content -LiteralPath $Record
        if (!$recordData.restored) { throw 'Default audio roles differ from the saved baseline' }
    }
    Start-Sleep -Milliseconds 350
    Play-Tone $original[0] 1433 $false
} finally {
    if ($alt) { $alt.Dispose() }
    $en.Dispose()
}
