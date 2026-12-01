param([Parameter(Mandatory)][string]$Binaries, [Parameter(Mandatory)][string]$Output)
$ErrorActionPreference='Stop'
$bin=(Resolve-Path -LiteralPath $Binaries).Path
$out=(New-Item -ItemType Directory -Path $Output -Force).FullName
foreach ($name in 'original.exe','candidate.exe','window.exe','inputs.jsonl') {
    Copy-Item -LiteralPath (Join-Path $bin $name) -Destination $out -Force
}
Push-Location -LiteralPath $out
try {
    $tool=Join-Path $bin 'rust-anything.exe'
    $expected=@('1 1 1 1','1 1 1 1','1 0 1 0','0 0 1 0','0 0 1 0','1 1 1 1')
    $i=0
    foreach ($line in Get-Content inputs.jsonl) {
        $row=$line|ConvertFrom-Json
        $arguments=$row.args
        $value=& ./original.exe @arguments
        if ($LASTEXITCODE -ne 0 -or $value -ne $expected[$i]) {throw "Unexpected reference for $($row.name): $value"}
        $i++
    }
    & $tool app record . --no-traps --name windows-app-close --inputs inputs.jsonl -- ./original.exe
    if ($LASTEXITCODE) {throw 'Reference recording failed'}
    $json=& $tool app replay . --build ./candidate.exe --json
    $json | Set-Content replay.json -Encoding UTF8
    $result=$json|ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $result.total -ne $expected.Count -or $result.passed -ne $expected.Count -or $result.skipped -ne 0) {throw 'Close replay did not match'}
} finally { Pop-Location }
