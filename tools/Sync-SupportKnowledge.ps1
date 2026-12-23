[CmdletBinding()]
param(
    [string]$RemoteHost = "atipiu-home@192.168.1.30",
    [string]$RemoteKnowledgeDir = "~/piulink-support/knowledge",
    [string]$SupportRoot = "",
    [switch]$SkipUpload
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($SupportRoot)) {
    $SupportRoot = Join-Path (Split-Path $RepoRoot -Parent) "piulink-support"
}
$Builder = Join-Path $SupportRoot "scripts\build_code_index.py"
$KnowledgeDir = Join-Path $SupportRoot "knowledge"

$Python = "C:\Users\15227\.hub\runtimes\python\python.exe"
if (-not (Test-Path $Python)) {
    $Python = "python"
}

Write-Host "[1/2] Rebuilding compact code knowledge index..."
& $Python $Builder --repo-root $RepoRoot --output (Join-Path $KnowledgeDir "code_index.json")
if ($LASTEXITCODE -ne 0) {
    throw "build_code_index.py failed with exit code $LASTEXITCODE"
}

if ($SkipUpload) {
    Write-Host "[2/2] -SkipUpload specified; local code_index.json updated."
    exit 0
}

function Assert-SafeSshHost {
    param([string]$HostName)
    if ([string]::IsNullOrWhiteSpace($HostName) -or $HostName -notmatch '^[A-Za-z0-9][A-Za-z0-9._@:-]{0,127}$') {
        throw "Unsafe SSH host name: '$HostName'"
    }
}

function Assert-SafeRemoteKnowledgeDir {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path) -or $Path -notmatch '^(~/|/)?[A-Za-z0-9._/-]+$' -or $Path -eq '/' -or $Path -eq '~' -or $Path -eq '~/' -or $Path -match '(^|/)\.\.(/|$)') {
        throw "Unsafe remote knowledge directory: '$Path'"
    }
}

function ConvertTo-PosixSingleQuoted {
    param([string]$Value)
    return "'" + $Value.Replace("'", "'\''") + "'"
}

function ConvertTo-RemotePosixPathExpr {
    param([string]$Path)
    if ($Path.StartsWith("~/")) {
        $rest = $Path.Substring(2)
        return '"$HOME"/' + (ConvertTo-PosixSingleQuoted $rest)
    }
    return ConvertTo-PosixSingleQuoted $Path
}

Assert-SafeSshHost -HostName $RemoteHost
Assert-SafeRemoteKnowledgeDir -Path $RemoteKnowledgeDir

Write-Host "[2/2] Syncing knowledge (*.md + code_index.json + lookup.py + src/) to $RemoteHost`:$RemoteKnowledgeDir..."
$TarName = "piulink-support-knowledge-src-$PID.tar.gz"
$SrcTar = Join-Path $env:TEMP $TarName
if (Test-Path $SrcTar) { Remove-Item $SrcTar -Force }
tar -czf $SrcTar -C (Join-Path $KnowledgeDir "src") .
if ($LASTEXITCODE -ne 0) {
    throw "tar knowledge/src failed with exit code $LASTEXITCODE"
}

$Files = @()
$Files += Get-ChildItem -Path $KnowledgeDir -Filter "*.md" | Select-Object -ExpandProperty FullName
$Files += (Join-Path $KnowledgeDir "code_index.json")
$Files += (Join-Path $KnowledgeDir "lookup.py")
$Files += $SrcTar

& scp -o ConnectTimeout=8 -- @Files "${RemoteHost}:${RemoteKnowledgeDir}/"
if ($LASTEXITCODE -ne 0) {
    throw "scp sync failed with exit code $LASTEXITCODE"
}

$RemoteDirExpr = ConvertTo-RemotePosixPathExpr $RemoteKnowledgeDir
$TarNameExpr = ConvertTo-PosixSingleQuoted $TarName
& ssh -o ConnectTimeout=8 -- $RemoteHost "set -eu; dir=$RemoteDirExpr; tar_name=$TarNameExpr; mkdir -p -- `"`$dir/src`" && tar -xzf `"`$dir/`$tar_name`" -C `"`$dir/src`" && rm -f -- `"`$dir/`$tar_name`""
if ($LASTEXITCODE -ne 0) {
    throw "remote extract failed with exit code $LASTEXITCODE"
}

Write-Host "Done! Support bot hot-reloads code_index.json & src/ automatically on next query."
