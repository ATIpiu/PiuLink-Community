//! Guided installation for Windows virtual microphone / speaker audio drivers.
//!
//! Priority order:
//! 1. Already ready (PiuLinkMic, VB-Cable, or Steam Streaming Microphone detected).
//! 2. Bundled signed native `PiuLinkMic.inf` package (if shipped with the MSI).
//! 3. Official unmodified VB-Audio Virtual Cable (`vb-cable.com`, donationware):
//!    downloaded directly from VB-Audio's official CDN, verified via Authenticode
//!    (Microsoft WHCP for the kernel driver + Vincent Burel EV for the official setup),
//!    and launched elevated so the user completes the official installer UI.
//!    Default Windows playback & recording endpoints are snapshotted before launch
//!    and restored immediately afterward so system speakers are not hijacked.

use super::manager::VirtualDeviceManager;
#[cfg(windows)]
use super::probe::{query_default_audio_endpoints, restore_default_audio_endpoints};
#[cfg(windows)]
use super::vdd::{
    download_vdd_archive_to_file_verified, has_non_reparse_ancestors, hidden_command,
    resolve_powershell_path, run_elevated_executable,
};
use anyhow::{bail, Result};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VbCableAssets {
    pub(super) setup_exe: PathBuf,
    pub(super) driver_sys: Option<PathBuf>,
    pub(super) driver_cat: Option<PathBuf>,
}

pub(super) fn vbcable_download_cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("PiuLink").join("vbcable-cache")
}

/// Locates the official VB-Cable setup executable and Win10 kernel driver files
/// inside an extracted archive directory.
pub(super) fn find_vbcable_setup_assets(root: &Path, want_arm64: bool) -> Option<VbCableAssets> {
    if !root.is_dir() {
        return None;
    }
    let mut setup_x64 = None;
    let mut setup_x86 = None;
    let mut driver_sys = None;
    let mut driver_cat = None;

    let want_sys = if want_arm64 {
        "vbaudio_cable64arm_win10.sys"
    } else {
        "vbaudio_cable64_win10.sys"
    };

    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            match lower.as_str() {
                "vbcable_setup_x64.exe" => setup_x64 = Some(p),
                "vbcable_setup.exe" => setup_x86 = Some(p),
                name if name == want_sys => driver_sys = Some(p),
                "vbaudio_cable64_win10.cat" => driver_cat = Some(p),
                _ => {}
            }
        }
    }

    let setup_exe = setup_x64.or(setup_x86)?;
    Some(VbCableAssets {
        setup_exe,
        driver_sys,
        driver_cat,
    })
}

#[cfg(windows)]
fn verify_vbcable_authenticode_signatures(ps: &Path, assets: &VbCableAssets) -> Result<()> {
    if !has_non_reparse_ancestors(&assets.setup_exe) {
        bail!(
            "拒绝加载含重解析点/符号链接的缓存驱动路径: {}",
            assets.setup_exe.display()
        );
    }
    let setup_lit = assets
        .setup_exe
        .to_string_lossy()
        .replace('\'', "''");

    let mut checks = vec![format!(
        "$sig = Get-AuthenticodeSignature -FilePath '{setup_lit}'; \
         if ($sig.Status -ne 'Valid') {{ throw \"Setup Authenticode invalid ($($sig.Status))\" }}; \
         if ($sig.SignerCertificate.Subject -notmatch 'BUREL VINCENT|VB-Audio') {{ throw \"Untrusted setup signer ($($sig.SignerCertificate.Subject))\" }};"
    )];

    for drv in [&assets.driver_sys, &assets.driver_cat].into_iter().flatten() {
        if !has_non_reparse_ancestors(drv) {
            bail!("拒绝加载含重解析点的驱动文件: {}", drv.display());
        }
        let lit = drv.to_string_lossy().replace('\'', "''");
        checks.push(format!(
            "$sig = Get-AuthenticodeSignature -FilePath '{lit}'; \
             if ($sig.Status -ne 'Valid') {{ throw \"Driver Authenticode invalid for {lit} ($($sig.Status))\" }}; \
             if ($sig.SignerCertificate.Subject -notmatch 'Microsoft|BUREL VINCENT') {{ throw \"Untrusted driver signer ($($sig.SignerCertificate.Subject))\" }};"
        ));
    }

    let script = format!("$ErrorActionPreference = 'Stop'; {}", checks.join(" "));
    let out = hidden_command(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("VB-Cable 官方驱动包数字签名校验失败：{stderr}");
    }
    Ok(())
}

pub(super) fn is_allowed_vbcable_download_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://download.vb-audio.com/")
        || lower.starts_with("https://vb-audio.com/")
        || lower.starts_with("https://www.vb-audio.com/")
}

#[cfg(windows)]
fn download_and_extract_vbcable(ps: &Path, want_arm64: bool) -> Result<VbCableAssets> {
    let cache_dir = vbcable_download_cache_dir();
    let ext_dir = cache_dir.join("ext");

    if let Some(cached) = find_vbcable_setup_assets(&ext_dir, want_arm64) {
        if verify_vbcable_authenticode_signatures(ps, &cached).is_ok() {
            return Ok(cached);
        }
        let _ = fs::remove_dir_all(&ext_dir);
    }

    fs::create_dir_all(&cache_dir)?;
    let zip_path = cache_dir.join("VBCABLE_Driver_Pack.zip");
    let mut last_err = String::new();
    let mut downloaded = false;

    for url in crate::official_links::VB_CABLE_PACK_URLS {
        match download_vdd_archive_to_file_verified(
            url,
            &zip_path,
            is_allowed_vbcable_download_url,
            None,
        ) {
            Ok(_) => {
                downloaded = true;
                break;
            }
            Err(err) => {
                last_err = format!("{url}: {err}");
            }
        }
    }

    if !downloaded {
        bail!(
            "无法从 VB-Audio 官网下载虚拟音频驱动包（{last_err}）。请点击「官方下载页」手动下载安装。"
        );
    }

    let _ = fs::remove_dir_all(&ext_dir);
    fs::create_dir_all(&ext_dir)?;
    let zip_lit = zip_path.to_string_lossy().replace('\'', "''");
    let ext_lit = ext_dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath '{zip_lit}' -DestinationPath '{ext_lit}' -Force"
    );
    let out = hidden_command(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("解压 VB-Cable 官方驱动包失败：{stderr}");
    }

    let Some(assets) = find_vbcable_setup_assets(&ext_dir, want_arm64) else {
        bail!("VB-Cable 驱动包中未找到安装程序 VBCABLE_Setup_x64.exe。");
    };
    verify_vbcable_authenticode_signatures(ps, &assets)?;
    Ok(assets)
}

/// Guided one-click setup for Windows virtual microphone (and VB-Cable virtual speaker).
///
/// Mirrors the virtual display (`install_vdd_from_winget`) experience:
/// - Uses bundled `PiuLinkMic.inf` when shipped with the installer;
/// - Otherwise downloads the official unmodified VB-Cable package from `vb-audio.com`,
///   verifies its Authenticode signatures, snapshots current Windows default audio
///   endpoints, launches the official elevated installer UI, restores default endpoints
///   on completion, and re-probes live device readiness.
pub fn install_virtual_microphone_guided() -> Result<String> {
    #[cfg(not(windows))]
    {
        bail!("Windows 虚拟麦克风驱动引导仅支持在 Windows 主机上运行。");
    }
    #[cfg(windows)]
    {
        let mgr = VirtualDeviceManager::default();
        let initial = mgr.probe();
        if initial.mic_ready {
            return Ok(format!(
                "虚拟麦克风已就绪（当前状态：{}），无需重复安装。",
                initial.mic_status
            ));
        }

        // 1. Prefer bundled signed PiuLinkMic package when present.
        if mgr.has_mic_package() {
            let direct = mgr.dispatch_flag_with_os("--msi-install-microphone", true);
            if direct.is_err() {
                let elevated = std::env::current_exe().ok().and_then(|exe| {
                    run_elevated_executable(
                        &exe,
                        "--msi-install-microphone",
                        exe.parent(),
                        true,
                    )
                    .ok()
                });
                if elevated != Some(0) {
                    if let Err(err) = direct {
                        bail!("内置 PiuLinkMic 驱动安装失败：{err}");
                    }
                }
            }
            let after = mgr.probe();
            if after.mic_ready {
                return Ok(format!(
                    "PiuLinkMic 虚拟麦克风安装完成（当前状态：{}）。",
                    after.mic_status
                ));
            }
        }

        // 2. Download & verify official VB-Audio Virtual Cable package (vb-cable.com).
        let ps = resolve_powershell_path();
        let want_arm64 = cfg!(target_arch = "aarch64");
        let assets = download_and_extract_vbcable(&ps, want_arm64)?;

        // Snapshot current default playback & recording devices so VB-Cable does not
        // hijack the host's default speakers and silence local audio.
        let (prev_render, prev_capture) = query_default_audio_endpoints();

        // Launch the official VB-Cable installer visibly with UAC elevation so the user
        // clicks "Install Driver" in VB-Audio's own installer UI.
        let work_dir = assets.setup_exe.parent();
        let launch_res = run_elevated_executable(&assets.setup_exe, "", work_dir, false);

        // Always restore the user's previous default playback/capture endpoints after
        // the installer exits (even if the user closed it early).
        if prev_render.is_some() || prev_capture.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(400));
            restore_default_audio_endpoints(prev_render.as_deref(), prev_capture.as_deref());
        }

        if let Err(err) = launch_res {
            let msg = err.to_string();
            if msg.contains("cancelled") {
                bail!("已取消管理员授权，未能启动 VB-Cable 安装程序。");
            }
            bail!("启动 VB-Cable 官方安装程序失败：{msg}。可点击「官方下载页」手动安装。");
        }

        let after = mgr.probe();
        if after.mic_ready {
            Ok(format!(
                "VB-Cable 虚拟音频驱动已就绪，并已自动恢复系统默认播放/录音设备（当前状态：{}）。",
                after.mic_status
            ))
        } else {
            Ok(
                "VB-Cable 官方安装程序已结束，系统默认扬声器已保护恢复。若刚才已点击「Install Driver」但此处仍显示未安装，请重启电脑后自动识别；若未完成安装，可再次点击一键安装。"
                    .to_string(),
            )
        }
    }
}
