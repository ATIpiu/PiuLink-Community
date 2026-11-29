[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$EngineDirectory,
    [string]$RuntimeDirectory
)
$ErrorActionPreference = 'Stop'
$engine = (Resolve-Path -LiteralPath $EngineDirectory).Path
if (!$RuntimeDirectory) {
    $redist = $env:VCToolsRedistDir
    if (!$redist) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
        $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if (!$vs) { throw 'Install the Visual Studio x64 C++ build tools or specify PiuLinkVcRuntimeDirectory.' }
        $version = (Get-Content -Raw -LiteralPath (Join-Path $vs 'VC/Auxiliary/Build/Microsoft.VCRedistVersion.default.txt')).Trim()
        $redist = Join-Path $vs "VC/Redist/MSVC/$version"
    }
    $RuntimeDirectory = (Get-ChildItem -LiteralPath (Join-Path $redist 'x64') -Directory -Filter 'Microsoft.VC*.CRT' |
        Sort-Object Name -Descending | Select-Object -First 1).FullName
}
if (!$RuntimeDirectory -or !(Test-Path -LiteralPath (Join-Path $RuntimeDirectory 'vcruntime140.dll') -PathType Leaf)) {
    throw 'The Microsoft x64 CRT redistribution directory is incomplete.'
}

Import-Module (Join-Path $PSHOME 'Modules/Microsoft.PowerShell.Security/Microsoft.PowerShell.Security.psd1') -ErrorAction Stop

function Assert-X64MicrosoftDll([IO.FileInfo]$file) {
    $signature = Get-AuthenticodeSignature -LiteralPath $file.FullName
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(?:^|, )O=Microsoft Corporation(?:,|$)') {
        throw "Invalid Microsoft signature on $($file.Name)."
    }
    $reader = [IO.BinaryReader]::new($file.OpenRead())
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw "Expected x64 PE: $($file.Name)" }
    } finally { $reader.Dispose() }
}

function Get-DllVersion([IO.FileInfo]$file) {
    $v = $file.VersionInfo
    return [version]::new($v.FileMajorPart, $v.FileMinorPart, $v.FileBuildPart, $v.FilePrivatePart)
}

foreach ($file in Get-ChildItem -LiteralPath $RuntimeDirectory -Filter '*.dll' -File) {
    Assert-X64MicrosoftDll $file
    $destination = Join-Path $engine $file.Name
    if (Test-Path -LiteralPath $destination) {
        $existing = Get-Item -LiteralPath $destination
        Assert-X64MicrosoftDll $existing
        if ((Get-DllVersion $existing) -ge (Get-DllVersion $file)) { continue }
    }
    Copy-Item -LiteralPath $file.FullName -Destination $destination -Force
}
