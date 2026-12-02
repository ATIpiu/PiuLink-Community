[CmdletBinding()]
param(
    [string]$SourceDirectory = (Join-Path $PSScriptRoot '..\work\moonlight-qt'),
    [string]$QtRoot = 'C:\Qt',
    [string]$BuildToolsRoot = 'C:\BuildTools',
    [string]$OutputDirectory,
    [string]$Python = "python",
    [switch]$SkipDeploy
)

$ErrorActionPreference = 'Stop'
$engineRoot = [IO.Path]::GetFullPath($PSScriptRoot)
$clientRoot = [IO.Path]::GetFullPath((Join-Path $engineRoot '..'))
$repoRoot = [IO.Path]::GetFullPath((Join-Path $clientRoot '..\..'))
$sourceRoot = [IO.Path]::GetFullPath($SourceDirectory)
$manifest = Get-Content -LiteralPath (Join-Path $engineRoot 'upstream.json') -Raw | ConvertFrom-Json
$qtBin = Join-Path $QtRoot "$($manifest.qtVersion)\$($manifest.qtArchitecture)\bin"
$qmake = Join-Path $qtBin 'qmake.exe'
$deployQt = Join-Path $qtBin 'windeployqt.exe'
$vcvars = Join-Path $BuildToolsRoot 'VC\Auxiliary\Build\vcvarsall.bat'

foreach ($required in @($sourceRoot, $qmake, $vcvars)) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Required build input was not found: $required" }
}

$actualSource = (git -C $sourceRoot rev-parse HEAD).Trim()
if ($actualSource -ne $manifest.upstreamCommit) {
    throw "Moonlight source mismatch. Expected $($manifest.upstreamCommit), got $actualSource."
}
. (Join-Path $PSScriptRoot '../../stream-engine/PatchSet.ps1')
Sync-PiuLinkPatchSet -Source $sourceRoot -Patches @($manifest.patches | ForEach-Object { Join-Path $engineRoot $_ })
foreach ($group in ($manifest.dependencyPatches | Group-Object directory)) {
    Sync-PiuLinkPatchSet -Source (Join-Path $sourceRoot $group.Name) -Patches @($group.Group | ForEach-Object { Join-Path $engineRoot $_.patch })
}

$buildRoot = Join-Path $sourceRoot 'build\piulink-rust-x64-release'
New-Item -ItemType Directory -Path $buildRoot -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $repoRoot 'assets/brand/exports/windows/piulink-host.ico') -Destination (Join-Path $sourceRoot 'app/piulink.ico') -Force
Copy-Item -LiteralPath (Join-Path $repoRoot 'assets/brand/piulink-app-icon-light.svg') -Destination (Join-Path $sourceRoot 'app/res/piulink.svg') -Force
$qmakeProject = Join-Path $sourceRoot 'moonlight-qt.pro'
$jom = Join-Path $sourceRoot 'scripts\jom.exe'
$portable = Join-Path $repoRoot 'engines/rust/integration/portable'
& $Python (Join-Path $portable 'qt.py') windows $sourceRoot $buildRoot
if ($LASTEXITCODE) { throw 'Rust client core preparation failed.' }
& $Python (Join-Path $repoRoot 'packages/client-core/key-mapping/prepare-qt.py') $sourceRoot --windows-keypad
if ($LASTEXITCODE) { throw 'Qt keyboard mapping preparation failed.' }
$nativeCommand = "set `"QMAKEFEATURES=$portable`" && set `"PIULINK_CORE_STAGE=$buildRoot/piulink-core`" && call `"$vcvars`" amd64 && cd /d `"$buildRoot`" && `"$qmake`" -r `"$qmakeProject`" CONFIG+=piulink_headless && `"$jom`" -j8 release"
& cmd.exe /d /s /c $nativeCommand
if ($LASTEXITCODE -ne 0) { throw "PiuLink Moonlight native build failed with exit code $LASTEXITCODE." }

$builtExe = Join-Path $buildRoot 'app\release\Moonlight.exe'
if (-not (Test-Path -LiteralPath $builtExe)) { throw "Native build did not produce $builtExe" }
$exports = & cmd.exe /d /s /c "call `"$vcvars`" amd64 >nul && dumpbin /nologo /exports `"$builtExe`""
if ($LASTEXITCODE) { throw 'Cannot inspect the built streaming engine.' }
$imports = & cmd.exe /d /s /c "call `"$vcvars`" amd64 >nul && dumpbin /nologo /dependents `"$builtExe`""
if ($LASTEXITCODE -or ($imports -match 'Qt\d+(Quick|Qml)')) { throw 'The packaged player unexpectedly requires Qt Quick or QML.' }
$exportNames = foreach ($line in $exports) {
    if ($line -match '^\s*\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\S+)') {
        $Matches[1]
    }
}
foreach ($symbol in 'pl_frame_stage', 'pl_video_receive_state_new', 'pl_video_receive_state_free', 'pl_video_receive_poll_timeout', 'pl_video_receive_first_packet', 'pl_video_receive_frame_complete', 'pl_video_receive_no_frame_expired', 'pl_video_receive_has_first_packet', 'pl_client_video_loss_reset', 'pl_client_video_loss_seen', 'pl_client_video_loss_delivered', 'pl_client_video_loss_complete', 'pl_client_video_loss_take', 'pl_client_video_reconstruct_plan', 'pl_client_video_transition', 'pl_client_video_should_report_gap', 'pl_android_video_drop_frame_policy', 'pl_android_video_header_state', 'pl_android_video_packet_sequence', 'pl_android_video_final_gate', 'pl_android_video_reassembly_disposition', 'pl_block_reset', 'pl_block_accept', 'pl_block_entry', 'pl_video_recover', 'pl_audio_recover', 'pl_audio_queue_new', 'pl_audio_queue_add', 'pl_audio_queue_pop', 'pl_audio_queue_free', 'pl_client_bridge_command', 'pl_client_bridge_virtual_gamepad', 'pl_rtsp_parse', 'pl_client_opus_sdp', 'pl_client_rtsp_tcp', 'pl_client_rtsp_seal', 'pl_client_rtsp_open', 'pl_client_rtsp_handshake', 'pl_client_rtsp_video_format', 'pl_client_rtsp_enet', 'pl_client_rtsp_request', 'pl_client_sdp_offer', 'pl_nal_fragment_policy', 'pl_client_pacer_vsync_target', 'pl_client_pacer_render_target', 'pl_client_auto_bitrate_startup', 'pl_client_auto_bitrate_new', 'pl_client_auto_bitrate_new_with_options', 'pl_client_auto_bitrate_observe', 'pl_client_auto_bitrate_free', 'pl_client_throughput_new', 'pl_client_throughput_observe', 'pl_client_throughput_free', 'pl_client_decoder_observe', 'pl_client_decoder_decoded', 'pl_client_render_color_plan', 'pl_client_audio_begin', 'pl_client_audio_sdl_submit', 'pl_client_audio_sync_new', 'pl_client_audio_sync_first_packet', 'pl_client_audio_sync_timeout', 'pl_client_audio_sync_should_drop', 'pl_client_audio_sync_pending_packets', 'pl_client_audio_sync_free', 'pl_client_soundio_score', 'pl_client_soundio_write', 'pl_client_connection_start', 'pl_client_connection_unwind', 'pl_client_termination_signal', 'pl_client_termination_classify', 'pl_write_key', 'pl_pointer_relative', 'pl_pad_write', 'pl_batch_input', 'pl_client_control_seal', 'pl_client_control_open', 'pl_control_poll_plan', 'pl_control_poll_timeout', 'pl_control_timeout_result', 'pl_enet_wait', 'pl_feedback_kind', 'pl_feedback_parse', 'pl_feedback_can_collapse', 'pl_feedback_hdr', 'pl_client_control_route', 'pl_opus_crypt') {
    if ($exportNames -cnotcontains $symbol) { throw "Missing Rust export $symbol in $builtExe" }
}
foreach ($symbol in 'pl_client_loss_feedback', 'pl_client_request_idr', 'pl_client_request_invalidation', 'pl_client_rtsp_description', 'pl_client_rtsp_setup_metadata', 'pl_audio_decode_input', 'pl_android_input_worker', 'pl_client_host_route_mask', 'pl_client_host_match', 'pl_client_host_defer_manual', 'pl_client_host_accept', 'pl_client_decoder_attempt', 'pl_client_decoder_capabilities', 'pl_client_decoder_threads') {
    if ($exportNames -cnotcontains $symbol) { throw "Missing Rust export $symbol in $builtExe" }
}
$antiHookingDll = Join-Path $buildRoot 'AntiHooking\release\AntiHooking.dll'
foreach ($symbol in 'pl_client_stream_menu_show', 'pl_client_stream_bar_draw', 'pl_client_pair',
                    'pl_client_headless_route', 'pl_client_headless_event') {
    if ($exportNames -cnotcontains $symbol) { throw "Missing Rust export $symbol in $builtExe" }
}
if (-not (Test-Path -LiteralPath $antiHookingDll)) { throw "Native build did not produce $antiHookingDll" }
if ($SkipDeploy) { Write-Output $builtExe; return }

$versionLabel = "$($manifest.upstreamRelease.TrimStart('v'))-piulink.$($manifest.piulinkRevision)"
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    $OutputDirectory = Join-Path $repoRoot "artifacts\windows-engine\PiuLink-Client-$versionLabel-x64"
}
$deployRoot = [IO.Path]::GetFullPath($OutputDirectory)
if (-not $deployRoot.StartsWith(($repoRoot.TrimEnd('\') + '\'), [StringComparison]::OrdinalIgnoreCase)) {
    throw "Output directory must remain inside the repository: $deployRoot"
}
if (Test-Path -LiteralPath $deployRoot) { Remove-Item -LiteralPath $deployRoot -Recurse -Force }
New-Item -ItemType Directory -Path $deployRoot -Force | Out-Null
Copy-Item -LiteralPath $builtExe -Destination (Join-Path $deployRoot 'PiuLink-Stream.exe')
Copy-Item -LiteralPath $antiHookingDll -Destination $deployRoot
Copy-Item -Path (Join-Path $sourceRoot 'libs\windows\lib\x64\*.dll') -Destination $deployRoot
Copy-Item -LiteralPath (Join-Path $sourceRoot 'app\SDL_GameControllerDB\gamecontrollerdb.txt') -Destination $deployRoot
& $deployQt --dir $deployRoot --release `
    --no-opengl-sw --no-sql --no-system-d3d-compiler --no-system-dxc-compiler `
    --skip-plugin-types qmltooling,generic --no-ffmpeg $builtExe
if ($LASTEXITCODE -ne 0) { throw "Qt runtime deployment failed with exit code $LASTEXITCODE." }

# windeployqt only discovers the compiler runtime when it inherits a Visual Studio
# developer environment. Keep deployment deterministic by staging the matching
# redistributable runtime directly from the Build Tools installation.
$vcRedistRoot = Join-Path $BuildToolsRoot 'VC\Redist\MSVC'
$vcRuntimeDirectory = Get-ChildItem -LiteralPath $vcRedistRoot -Directory |
    Where-Object { $_.Name -match '^\d+(\.\d+)+$' } |
    Sort-Object { [version]$_.Name } -Descending |
    ForEach-Object { Join-Path $_.FullName 'x64\Microsoft.VC143.CRT' } |
    Where-Object { Test-Path -LiteralPath $_ } |
    Select-Object -First 1
if (-not $vcRuntimeDirectory) {
    throw "Visual C++ x64 runtime was not found under $vcRedistRoot."
}
Copy-Item -Path (Join-Path $vcRuntimeDirectory '*.dll') -Destination $deployRoot -Force

Copy-Item -LiteralPath (Join-Path $engineRoot 'upstream.json') -Destination (Join-Path $deployRoot 'PiuLink-Engine-Manifest.json')
Copy-Item -LiteralPath (Join-Path $clientRoot 'installers\licenses\Moonlight-NOTICE.md') -Destination $deployRoot
Write-Output "Built PiuLink $versionLabel at $deployRoot"
