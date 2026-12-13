//! Shared Matte Glass UI tokens, motion choreography, SVG icons, and localization for PiuLink (Windows + Android + Linux).

pub mod i18n;
pub mod icons;
pub mod motion;
pub mod theme;

pub use i18n::{
    catalog, resolve_language, supported_languages, translate, LanguageCatalog, LanguageSpec,
    Translator,
};
pub use icons::{
    icon_inner_svg, icon_svg, piulink_mark_svg, IconKind, ALL_ICONS, PIULINK_MARK_INNER_SVG,
    PIULINK_MARK_VIEWBOX,
};
pub use motion::{
    MotionPreset, NavDirection, KEYFRAME_NAMES, MOTION_CLASS_NAMES, MOTION_TOKEN_NAMES,
    PIULINK_MOTION_CSS,
};
pub use theme::{ThemeMode, PIULINK_THEME_CSS, REQUIRED_CSS_TOKENS};

/// Returns the combined Matte Glass theme + canonical 1:1 motion CSS stylesheet.
pub fn full_theme_css() -> String {
    format!("{}\n{}", theme::PIULINK_THEME_CSS, motion::PIULINK_MOTION_CSS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_theme_css_includes_theme_and_motion_contracts() {
        let css = full_theme_css();
        for token in REQUIRED_CSS_TOKENS {
            assert!(css.contains(token), "missing theme token in full_theme_css: {token}");
        }
        for token in MOTION_TOKEN_NAMES {
            assert!(css.contains(token), "missing motion token in full_theme_css: {token}");
        }
        for kf in KEYFRAME_NAMES {
            assert!(
                css.contains(&format!("@keyframes {kf}")),
                "missing keyframe in full_theme_css: {kf}"
            );
        }
        for cls in MOTION_CLASS_NAMES {
            assert!(
                css.contains(&format!(".{cls}")),
                "missing class in full_theme_css: .{cls}"
            );
        }
    }
}
