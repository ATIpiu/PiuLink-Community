& "$env:WINDIR/Microsoft.NET/Framework64/v4.0.30319/csc.exe" /nologo /target:winexe /optimize+ /out:"$PSScriptRoot\PiuLink-Files.exe" "$PSScriptRoot\Handoff.cs"
if($LASTEXITCODE){throw 'Build failed'}

