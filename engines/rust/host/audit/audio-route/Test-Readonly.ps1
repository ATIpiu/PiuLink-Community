$ErrorActionPreference='Stop'
if($env:USERNAME -cne 'WDAGUtilityAccount'){throw 'Sandbox only'}
$results='C:/PiuLinkQA/Results'
$test='audio_route::steam_package::tests::sandbox_checks_real_catalog_members_and_rejects_tampering'
$p=Start-Process -WindowStyle Hidden -FilePath (Join-Path $PSScriptRoot 'audio-tests.exe') -ArgumentList "--ignored --exact $test --nocapture" -Wait -PassThru -RedirectStandardOutput "$results/steam-package-verification.log" -RedirectStandardError "$results/steam-package-verification-error.log"
exit $p.ExitCode
