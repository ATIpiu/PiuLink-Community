[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PackageDirectory,
    [Parameter(Mandatory)][string]$PublishDirectory,
    [switch]$LayoutTest
)
$ErrorActionPreference = 'Stop'
$pkg = (Resolve-Path -LiteralPath $PackageDirectory).Path
$target = (New-Item -ItemType Directory -Force -Path "$PublishDirectory/drivers/speaker").FullName

if (Test-Path -LiteralPath "$pkg/PiuLinkSpeaker.inf" -PathType Leaf) {
    $files = 'PiuLinkSpeaker.inf', 'PiuLinkSpeaker.sys', 'PiuLinkSpeaker.cat'
    $expectedHwId = 'ROOT\PiuLinkSpeaker'
    $catalog = "$pkg/PiuLinkSpeaker.cat"
    $members = 'PiuLinkSpeaker.sys', 'PiuLinkSpeaker.inf'
} elseif (Test-Path -LiteralPath "$pkg/SteamStreamingSpeakers.inf" -PathType Leaf) {
    $files = 'SteamStreamingSpeakers.inf', 'SteamStreamingSpeakers.sys', 'steamstreamingspeakers.cat'
    $expectedHwId = 'ROOT\SteamStreamingSpeakers'
    $catalog = "$pkg/steamstreamingspeakers.cat"
    $members = 'SteamStreamingSpeakers.sys', 'SteamStreamingSpeakers.inf'
} else {
    throw "No recognized virtual speaker INF (PiuLinkSpeaker.inf or SteamStreamingSpeakers.inf) found in $pkg."
}

foreach ($file in $files) {
    if (!(Test-Path -LiteralPath "$pkg/$file" -PathType Leaf)) {
        throw "Missing virtual speaker component: $file"
    }
}
if (!(Select-String -LiteralPath "$pkg/$($files[0])" -SimpleMatch $expectedHwId -Quiet)) {
    throw "Unexpected virtual speaker hardware ID (expected $expectedHwId)."
}

if (!$LayoutTest) {
    $signTool = Get-ChildItem -Path "${env:ProgramFiles(x86)}/Windows Kits/10/bin/*/x64/signtool.exe" |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
    if (!$signTool) { throw 'Install Windows SDK SignTool on the build computer.' }
    $sig = Get-AuthenticodeSignature -FilePath $catalog
    if ($sig.Status -ne 'Valid' -or !$sig.SignerCertificate) {
        throw "Virtual speaker catalog signature is invalid: $($sig.Status)"
    }
    foreach ($member in $members) {
        & $signTool.FullName verify /q /kp /c $catalog "$pkg/$member"
        if ($LASTEXITCODE) { throw "Kernel catalog verification failed for $member." }
    }
}

foreach ($file in $files) {
    Copy-Item -LiteralPath "$pkg/$file" -Destination $target -Force
}
