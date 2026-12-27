[CmdletBinding()]
param(
    [string]$Remote = 'community',
    [string]$Branch = 'main',
    [string]$VpsHost = 'atipiu-vps',
    [string]$EditionDate = (Get-Date -Format 'yyyy-MM-dd'),
    [string]$ReleaseSlug = '',
    [switch]$SkipPull,
    [switch]$SkipVps,
    [switch]$SkipPush,
    [switch]$SkipWatch
)

$ErrorActionPreference = 'Stop'

$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$SiteDir = Join-Path $RepoRoot 'sites\downloads'
$SiteDist = Join-Path $SiteDir 'dist'

function Write-Phase([string]$Message) {
    Write-Host "`n=== $Message ===" -ForegroundColor Cyan
}

function Resolve-PythonExecutable {
    $candidates = @(
        $env:PYTHON,
        (Join-Path $env:USERPROFILE '.hub\runtimes\python\python.exe'),
        (Join-Path $env:USERPROFILE 'miniforge3\python.exe'),
        (Join-Path $env:USERPROFILE 'miniconda3\python.exe')
    )
    foreach ($cand in $candidates) {
        if (-not [string]::IsNullOrWhiteSpace($cand) -and (Test-Path -LiteralPath $cand -PathType Leaf)) {
            return $cand
        }
    }
    $cmd = Get-Command python.exe -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source -notmatch '\\Microsoft\\WindowsApps\\') {
        return $cmd.Source
    }
    throw 'Cannot locate a real Python executable (not WindowsApps alias).'
}

function ConvertTo-PosixSingleQuoted([string]$Value) {
    return "'" + $Value.Replace("'", "'\''") + "'"
}

function Assert-SafeSshHost([string]$HostName) {
    if ([string]::IsNullOrWhiteSpace($HostName) -or $HostName -notmatch '^[A-Za-z0-9][A-Za-z0-9._@:-]{0,127}$') {
        throw "Unsafe SSH host name: '$HostName'"
    }
}

function Assert-SafeReleaseSlug([string]$Slug) {
    if ([string]::IsNullOrWhiteSpace($Slug) -or $Slug -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$' -or $Slug.Contains('..')) {
        throw "Unsafe release slug: '$Slug'"
    }
}

function Deploy-VpsDelta([string]$DistDir, [string]$HostName, [string]$Slug) {
    Assert-SafeSshHost -HostName $HostName
    Assert-SafeReleaseSlug -Slug $Slug

    $indexHtml = Get-Content -LiteralPath (Join-Path $DistDir 'index.html') -Raw
    if ($indexHtml -notmatch 'src="/piulink/assets/' -or $indexHtml -notmatch 'href="/piulink/assets/') {
        throw 'Refusing VPS deployment: dist/index.html does not use /piulink/assets/.'
    }
    $includeItems = @('index.html', 'assets')
    $hasHelp = Test-Path -LiteralPath (Join-Path $DistDir 'help') -PathType Container
    $hasSitemap = Test-Path -LiteralPath (Join-Path $DistDir 'sitemap.xml') -PathType Leaf
    $hasAnnouncements = Test-Path -LiteralPath (Join-Path $DistDir 'announcements.json') -PathType Leaf
    $hasAssistSh = Test-Path -LiteralPath (Join-Path $DistDir 'assist.sh') -PathType Leaf
    if ($hasHelp) {
        $includeItems += 'help'
    }
    if ($hasSitemap) {
        $includeItems += 'sitemap.xml'
    }
    if ($hasAnnouncements) {
        $includeItems += 'announcements.json'
    }
    if ($hasAssistSh) {
        $includeItems += 'assist.sh'
    }
    $removeTargets = @('"$rel/piulink/assets"', '"$rel/piulink/index.html"')
    if ($hasHelp) {
        $removeTargets += '"$rel/piulink/help"'
    }
    if ($hasSitemap) {
        $removeTargets += '"$rel/piulink/sitemap.xml"'
    }
    if ($hasAnnouncements) {
        $removeTargets += '"$rel/piulink/announcements.json"'
    }
    if ($hasAssistSh) {
        $removeTargets += '"$rel/piulink/assist.sh"'
    }
    $removeCmd = "rm -rf -- $($removeTargets -join ' ')"
    $deltaTgz = Join-Path ([IO.Path]::GetTempPath()) "piulink-delta-$Slug.tgz"
    $remoteTgz = "/tmp/piulink-delta-$Slug.tgz"
    $slugQuoted = ConvertTo-PosixSingleQuoted $Slug
    $remoteTgzQuoted = ConvertTo-PosixSingleQuoted $remoteTgz
    & tar -C $DistDir -czf $deltaTgz @includeItems
    if ($LASTEXITCODE -ne 0) { throw 'Failed to create VPS delta archive.' }
    try {
        & scp -- $deltaTgz "${HostName}:$remoteTgz"
        if ($LASTEXITCODE -ne 0) { throw 'Failed to upload VPS delta archive.' }
        $remoteScript = @"
set -euo pipefail
slug=$slugQuoted
remote_tgz=$remoteTgzQuoted
suffix=`$(cut -d- -f1 /proc/sys/kernel/random/uuid)
rel="/var/www/atipiu-blog/releases/piulink-`${slug}-`${suffix}"
mkdir -p -- "`$rel"
cp -al /var/www/atipiu-blog/current/. "`$rel/"
$removeCmd
tar -xzf "`$remote_tgz" -C "`$rel/piulink"
chmod -R a+rX "`$rel/piulink/assets"
[ -d "`$rel/piulink/help" ] && chmod -R a+rX "`$rel/piulink/help"
chmod 644 "`$rel/piulink/index.html"
[ -f "`$rel/piulink/sitemap.xml" ] && chmod 644 "`$rel/piulink/sitemap.xml"
[ -f "`$rel/piulink/announcements.json" ] && chmod 644 "`$rel/piulink/announcements.json"
[ -f "`$rel/piulink/assist.sh" ] && chmod 644 "`$rel/piulink/assist.sh"
ln -sfn "`$rel" /var/www/atipiu-blog/current_tmp
mv -Tf /var/www/atipiu-blog/current_tmp /var/www/atipiu-blog/current
rm -f -- "`$remote_tgz"
cur_real=`$(readlink -f /var/www/atipiu-blog/current)
ls -1dt /var/www/atipiu-blog/releases/piulink-* 2>/dev/null | tail -n +5 | while IFS= read -r old_rel; do
  [ "`$old_rel" = "`$cur_real" ] && continue
  case "`$old_rel" in
    /var/www/atipiu-blog/releases/piulink-*) rm -rf -- "`$old_rel" ;;
  esac
done
readlink /var/www/atipiu-blog/current
"@
        & ssh -- $HostName ($remoteScript -replace "`r", '')
        if ($LASTEXITCODE -ne 0) { throw 'Remote atomic VPS deployment failed.' }
    } finally {
        Remove-Item -LiteralPath $deltaTgz -Force -ErrorAction SilentlyContinue
    }
}

$PythonExe = Resolve-PythonExecutable

Push-Location $RepoRoot
try {
    if (-not $SkipPull) {
        Write-Phase "Pulling Latest Catalog From $Remote/$Branch"
        & git pull --rebase --autostash $Remote $Branch
        if ($LASTEXITCODE -ne 0) { throw "git pull --rebase $Remote $Branch failed." }
    }

    Write-Phase 'Syncing Website Catalog, Integrity & GitHub README'
    & $PythonExe (Join-Path $RepoRoot 'tools\sync-public-surfaces.py') --date $EditionDate
    if ($LASTEXITCODE -ne 0) { throw 'sync-public-surfaces.py failed.' }

    & node (Join-Path $SiteDir 'tools\release-integrity.mjs')
    if ($LASTEXITCODE -ne 0) { throw 'release-integrity verification failed.' }

    Write-Phase 'Building & Verifying Website SEO'
    if (-not (Test-Path -LiteralPath (Join-Path $SiteDir 'node_modules') -PathType Container)) {
        & npm --prefix $SiteDir ci --no-audit --no-fund
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed.' }
    }
    & npm --prefix $SiteDir run build -- --base=/piulink/
    if ($LASTEXITCODE -ne 0) { throw 'Website build failed.' }
    & npm --prefix $SiteDir run check:seo
    if ($LASTEXITCODE -ne 0) { throw 'Website SEO check failed.' }

    $channels = Get-Content -LiteralPath (Join-Path $RepoRoot 'updates\channels.json') -Raw | ConvertFrom-Json
    if ([string]::IsNullOrWhiteSpace($ReleaseSlug)) {
        $ReleaseSlug = ("win-$($channels.'win-suite'.version)-and-$($channels.'android-client'.version)") -replace '[^A-Za-z0-9._-]', ''
    }

    if (-not $SkipVps) {
        Write-Phase "Deploying Delta Bundle Atomically to $VpsHost (Before Git Push)"
        Deploy-VpsDelta -DistDir $SiteDist -HostName $VpsHost -Slug $ReleaseSlug
    }

    if (-not $SkipPush) {
        Write-Phase "Committing, Pushing & Verifying Live Sites ($Remote/$Branch)"
        $stagedPaths = @(
            'sites/downloads/src/catalog.js',
            'sites/downloads/src/device.js',
            'sites/downloads/src/Experience.jsx',
            'sites/downloads/src/Icons.jsx',
            'sites/downloads/src/mirrors.jsx',
            'sites/downloads/src/release-integrity.json',
            'updates/channels.json',
            'updates/channels.json.sig',
            'updates/maps',
            'tools/sync-public-surfaces.py',
            'tools/Publish-PublicSurfaces.ps1',
            'docs/user-guide/troubleshooting.md',
            'README.md'
        )
        & git add -- @stagedPaths
        if ($LASTEXITCODE -ne 0) { throw 'git add failed.' }
        $pending = & git diff --cached --name-only -- @stagedPaths
        if ($pending) {
            & git commit -m "chore(release): sync website and README ($ReleaseSlug)" -- @stagedPaths
            if ($LASTEXITCODE -ne 0) { throw 'git commit failed.' }
        }
        & git push $Remote "HEAD:$Branch"
        if ($LASTEXITCODE -ne 0) { throw "git push $Remote HEAD:$Branch failed." }

        if (-not $SkipWatch) {
            $headShaRaw = & git rev-parse HEAD
            if ($LASTEXITCODE -ne 0) { throw 'git rev-parse HEAD failed.' }
            $headSha = ($headShaRaw | Out-String).Trim()
            $runId = ''
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                Start-Sleep -Seconds 3
                $runsRaw = & gh run list -R ATIpiu/PiuLink-Community --workflow=website.yml --branch $Branch --limit 5 --json databaseId,headSha
                if ($LASTEXITCODE -ne 0) { throw 'gh run list failed.' }
                $runs = $runsRaw | ConvertFrom-Json
                $matched = $runs | Where-Object { $_.headSha -eq $headSha } | Select-Object -First 1
                if ($matched) { $runId = [string]$matched.databaseId; break }
            }
            if (-not $runId) {
                throw "Timed out waiting for website.yml workflow run for commit $headSha."
            }
            & gh run watch $runId -R ATIpiu/PiuLink-Community --exit-status
            if ($LASTEXITCODE -ne 0) { throw 'website.yml workflow failed.' }
            & node (Join-Path $SiteDir 'tools\check-live-seo.mjs')
            if ($LASTEXITCODE -ne 0) { throw 'check-live-seo.mjs failed.' }
        }
    }

    Write-Phase 'Public Surfaces Synced Successfully'
} finally {
    Pop-Location
}
