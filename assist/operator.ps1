param([Parameter(Mandatory)][ValidatePattern('^[0-9]{8}$')][string]$Code)
$ErrorActionPreference='Stop'
$key=Get-Content "$env:LOCALAPPDATA/PiuLinkAssist/operator.dpapi" | ConvertTo-SecureString
try {
 $env:ASSIST_KEY=[Net.NetworkCredential]::new('', $key).Password
 & "$PSScriptRoot/target/release/assist-cli.exe" $Code
 if ($LASTEXITCODE) {throw "会话失败"}
} finally {Remove-Item Env:ASSIST_KEY -ErrorAction SilentlyContinue}
