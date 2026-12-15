//! Shared Matte Glass UI renderer & bundle exporter for the unified PiuLink Linux Integrated Suite.

use anyhow::{Context, Result};
use piulink_matte_ui::{
    catalog, full_theme_css, icon_svg, piulink_mark_svg, resolve_language, supported_languages,
    IconKind, PIULINK_THEME_CSS, REQUIRED_CSS_TOKENS,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

mod script_core;
mod script_wiring;
mod shell;
mod styles;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiBundleManifest {
    pub output_dir: PathBuf,
    pub language: String,
    pub theme: String,
    pub files: Vec<String>,
    pub css_token_count: usize,
    pub language_count: usize,
}

/// Returns the combined Matte Glass CSS (shared tokens + motion + Linux unified shell layout).
pub fn app_stylesheet() -> String {
    format!("{}\n{}", full_theme_css(), styles::LINUX_SHELL_CSS)
}

/// Renders the unified Matte Glass SPA HTML page.
/// When `ipc_token` is `Some(tok)`, the page talks to the live loopback Rust IPC server.
pub fn render_app_html(
    language_tag: &str,
    theme: &str,
    ipc_token: Option<&str>,
    smoke_mode: bool,
    verify_all_buttons: bool,
) -> String {
    let resolved_lang = resolve_language(language_tag);
    let theme_mode = if theme.eq_ignore_ascii_case("dark") {
        "dark"
    } else {
        "light"
    };
    let is_zh = resolved_lang.code.starts_with("zh");
    let mark_svg = piulink_mark_svg(28, "piulink-mark");
    let icon_devices = icon_svg(IconKind::Monitor, 18, "p-icon", false);
    let icon_host = icon_svg(IconKind::Shield, 18, "p-icon", false);
    let icon_ssh = icon_svg(IconKind::Terminal, 18, "p-icon", false);
    let icon_files = icon_svg(IconKind::Folder, 18, "p-icon", false);
    let icon_settings = icon_svg(IconKind::Settings2, 18, "p-icon", false);
    let icon_diag = icon_svg(IconKind::Radar, 18, "p-icon", false);

    let auth_connect_label = if is_zh {
        "授权并连接"
    } else {
        "Authorize &amp; Connect"
    };
    let token_js = serde_json::to_string(&ipc_token.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let lang_js = serde_json::to_string(&resolved_lang.code).unwrap_or_else(|_| "\"zh-CN\"".into());
    let theme_js = serde_json::to_string(theme_mode).unwrap_or_else(|_| "\"light\"".into());
    let css_link = if ipc_token.is_some() {
        "/theme.css"
    } else {
        "./theme.css"
    };


    let mut html = shell::render_shell_html(
        &resolved_lang.code,
        theme_mode,
        css_link,
        &mark_svg,
        &icon_devices,
        &icon_host,
        &icon_ssh,
        &icon_files,
        &icon_settings,
        &icon_diag,
        auth_connect_label,
    );
    html.push_str(&script_core::render_script_core(
        &token_js,
        if smoke_mode { "true" } else { "false" },
        if verify_all_buttons { "true" } else { "false" },
        &lang_js,
        &theme_js,
    ));
    html.push_str(&script_wiring::render_script_wiring());
    html
}

/// Writes the shared Matte Glass HTML/CSS/i18n/SVG UI bundle into `output_dir`.
pub fn export_ui_bundle(
    output_dir: &Path,
    language_tag: &str,
    theme: &str,
) -> Result<UiBundleManifest> {
    let resolved_lang = resolve_language(language_tag);
    let theme_mode = if theme.eq_ignore_ascii_case("dark") {
        "dark"
    } else {
        "light"
    };

    fs::create_dir_all(output_dir.join("icons"))
        .with_context(|| format!("create UI bundle dir {}", output_dir.display()))?;

    // 1. theme.css (full shared Matte Glass tokens + motion + shell layout)
    fs::write(output_dir.join("theme.css"), app_stylesheet())?;

    // 2. i18n.json
    let i18n_json = serde_json::to_string_pretty(&serde_json::json!({
        "selected": resolved_lang,
        "catalog": catalog(),
    }))?;
    fs::write(output_dir.join("i18n.json"), i18n_json)?;

    // 3. SVG mark & key icons
    let mark_svg = piulink_mark_svg(32, "piulink-mark");
    fs::write(output_dir.join("icons").join("piulink-mark.svg"), &mark_svg)?;
    fs::write(
        output_dir.join("icons").join("monitor.svg"),
        icon_svg(IconKind::Monitor, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("settings.svg"),
        icon_svg(IconKind::Settings2, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("power.svg"),
        icon_svg(IconKind::Power, 20, "p-icon", false),
    )?;

    // 4. index.html
    let html = render_app_html(language_tag, theme_mode, None, false, false);
    fs::write(output_dir.join("index.html"), html)?;

    Ok(UiBundleManifest {
        output_dir: output_dir.to_path_buf(),
        language: resolved_lang.code.clone(),
        theme: theme_mode.to_string(),
        files: vec![
            "index.html".to_string(),
            "theme.css".to_string(),
            "i18n.json".to_string(),
            "icons/piulink-mark.svg".to_string(),
            "icons/monitor.svg".to_string(),
            "icons/settings.svg".to_string(),
            "icons/power.svg".to_string(),
        ],
        css_token_count: REQUIRED_CSS_TOKENS.len(),
        language_count: supported_languages().len(),
    })
}

pub fn base_theme_css_bytes() -> usize {
    PIULINK_THEME_CSS.len()
}