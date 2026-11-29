param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference='Stop'
Get-ChildItem "$env:ProgramFiles/ATIPiu Labs/PiuLink Host/NAudio*.dll" | ForEach-Object { [Reflection.Assembly]::LoadFrom($_.FullName) | Out-Null }
$enumerator = [NAudio.CoreAudioApi.MMDeviceEnumerator]::new()
$device = $enumerator.GetDefaultAudioEndpoint('Render', 'Console')
$reader = [NAudio.Wave.WaveFileReader]::new($File)
$audio = $device.AudioClient
try {
    $mix = $audio.MixFormat
    $isFloat = $mix.Encoding -eq 'IeeeFloat' -or
               ($mix.Encoding -eq 'Extensible' -and $mix.SubFormat -eq [Guid]'00000003-0000-0010-8000-00aa00389b71')
    if (!$isFloat -or $reader.WaveFormat.Channels -ne $mix.Channels -or $mix.BitsPerSample -ne 32 -or $mix.SampleRate -ne 48000) {
        throw 'Expected a matching 48 kHz float speaker fixture'
    }
    $audio.Initialize('Shared', 'None', 2000000, 0, $mix, [Guid]::Empty)
    $render = $audio.AudioRenderClient
    $buffer = [byte[]]::new($audio.BufferSize * $mix.BlockAlign)
    $audio.Start()
    $until = [DateTime]::UtcNow.AddSeconds(15)
    while ($reader.Position -lt $reader.Length -or $audio.CurrentPadding -gt 0) {
        if ([DateTime]::UtcNow -gt $until) { throw 'Test playback timed out' }
        $free = $audio.BufferSize - $audio.CurrentPadding
        if ($free -gt 0 -and $reader.Position -lt $reader.Length) {
            $read = $reader.Read($buffer, 0, $free * $mix.BlockAlign)
            $frames = [int]($read / $mix.BlockAlign)
            $dest = $render.GetBuffer($frames)
            [Runtime.InteropServices.Marshal]::Copy($buffer, 0, $dest, $read)
            $render.ReleaseBuffer($frames, 'None')
        }
        Start-Sleep -Milliseconds 10
    }
    $audio.Stop()
} finally {
    $reader.Dispose()
    $audio.Dispose()
    $device.Dispose()
    $enumerator.Dispose()
}
