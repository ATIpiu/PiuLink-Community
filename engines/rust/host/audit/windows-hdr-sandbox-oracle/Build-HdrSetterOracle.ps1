param(
    [Parameter(Mandatory)][string]$LibDisplayDevice,
    [string]$VisualCpp = 'C:\BuildTools\VC\Tools\MSVC\14.44.35207',
    [string]$WindowsKits = 'C:\Program Files (x86)\Windows Kits\10',
    [string]$SdkVersion = '10.0.26100.0'
)

$ErrorActionPreference = 'Stop'
$revision = 'fe7e6a81f65deae91594702e1a185f47229745b9'
$origin = 'src/windows/win_api_layer.cpp'
$newline = [string][char]10
$upstream = (git -C $LibDisplayDevice show "${revision}:$origin") -join $newline
if ($LASTEXITCODE -ne 0) { throw 'Pinned libdisplaydevice source is missing.' }

function Copy-Definition([string]$Signature) {
    $position = $upstream.IndexOf($Signature, [StringComparison]::Ordinal)
    if ($position -lt 0) { throw "Pinned function missing: $Signature" }
    $opening = $upstream.IndexOf('{', $position)
    $depth = 1
    for ($end = $opening + 1; $end -lt $upstream.Length; $end++) {
        switch ($upstream[$end]) {
            '{' { $depth++ }
            '}' { $depth-- }
        }
        if ($depth -eq 0) { return $upstream.Substring($position, $end - $position + 1) }
    }
    throw "Unbalanced pinned function: $Signature"
}

$definitions = @(
    Copy-Definition 'bool is_W11_24H2_OrAbove('
    Copy-Definition 'std::optional<HdrState> WinApiLayer::getHdrState('
    Copy-Definition 'bool WinApiLayer::setHdrState('
)
$build = Join-Path $PSScriptRoot 'build'
$stage = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\sandbox-hdr-oracle-input\hdr-oracle'))
New-Item -ItemType Directory -Force -Path $build, $stage | Out-Null
$include = Join-Path $build 'pinned-libdisplaydevice.inc'
$expected = "// $revision $origin$newline" + ($definitions -join ($newline + $newline)) + $newline
[IO.File]::WriteAllText($include, $expected, [Text.UTF8Encoding]::new($false))

$compiler = Join-Path $VisualCpp 'bin\Hostx64\x64\cl.exe'
$kitInclude = Join-Path $WindowsKits "Include\$SdkVersion"
$kitLib = Join-Path $WindowsKits "Lib\$SdkVersion"
$resourceCompiler = Join-Path $WindowsKits "bin\$SdkVersion\x64\rc.exe"
$resource = Join-Path $build 'compatibility.res'
$source = Join-Path $PSScriptRoot 'oracle.cpp'
$object = Join-Path $build 'oracle.obj'
$exe = Join-Path $stage 'piulink-hdr-oracle.exe'
Push-Location $PSScriptRoot
try {
    & $resourceCompiler /nologo /fo $resource 'compatibility.rc'
    if ($LASTEXITCODE -ne 0) { throw 'Failed compiling embedded OS compatibility resource.' }
    $compile = @('/nologo', '/W4', '/EHsc', '/std:c++20', '/O2', '/MT', '/c',
        "/I$build", "/I$VisualCpp\include", "/I$kitInclude\ucrt", "/I$kitInclude\shared",
        "/I$kitInclude\um", "/Fo$object", $source)
    & $compiler @compile
    if ($LASTEXITCODE -ne 0) { throw 'Failed compiling pinned HDR setter oracle.' }
    $link = @('/nologo', '/MT', "/Fe$exe", $object, $resource, '/link', '/MANIFEST:NO',
        "/LIBPATH:$VisualCpp\lib\x64", "/LIBPATH:$kitLib\ucrt\x64", "/LIBPATH:$kitLib\um\x64",
        'User32.lib', 'Advapi32.lib')
    & $compiler @link
    if ($LASTEXITCODE -ne 0) { throw 'Failed linking pinned HDR setter oracle.' }
} finally {
    Pop-Location
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Test-GuestPinnedHdrSetter.ps1') -Destination $stage -Force
Get-ChildItem -LiteralPath $stage
