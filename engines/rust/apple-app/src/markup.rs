use std::collections::BTreeMap;

const MATTE_WORKSPACE_HTML: &str =
    include_str!("../../../../apps/macos-client/src/PiuLink.Mac/MatteWorkspace.html");

pub fn build_canonical_icons() -> BTreeMap<String, String> {
    let mut icons = BTreeMap::new();
    for kind in piulink_matte_ui::ALL_ICONS {
        let name = format!("{kind:?}");
        icons.insert(name, piulink_matte_ui::icon_inner_svg(*kind, false).to_owned());
    }
    icons.insert(
        "Mark".to_owned(),
        piulink_matte_ui::PIULINK_MARK_INNER_SVG.to_owned(),
    );
    icons
}

pub fn build_canonical_theme() -> Result<String, &'static str> {
    Ok(piulink_matte_ui::full_theme_css())
}

/// Builds the complete macOS Matte Glass HTML document purely in Rust (zero C#).
pub fn build_macos_matte_html() -> Result<String, &'static str> {
    let theme = build_canonical_theme()?;
    let icons = build_canonical_icons();
    if icons.len() < 40 || !icons.contains_key("Mark") {
        return Err("failed to extract canonical Matte Glass icons");
    }
    let icons_json = serde_json::to_string(&icons).map_err(|_| "failed to serialize icons")?;
    Ok(MATTE_WORKSPACE_HTML
        .replace("/* PIULINK_CANONICAL_THEME */", &theme)
        .replace("/* PIULINK_CANONICAL_ICONS */", &icons_json))
}
