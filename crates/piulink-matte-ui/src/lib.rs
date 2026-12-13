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
    PIULINK_MOTION_CSS, PLAN_B_DRAWER_DURATION_MS, PLAN_B_DRAWER_EASING, PLAN_B_MODAL_DURATION_MS,
    PLAN_B_SEGMENT_DURATION_MS, PLAN_B_TOAST_ENTER_MS, PLAN_B_TOAST_HOLD_MS,
};
pub use theme::{
    GlassElevationLevel, PlanBRadii, PlanBSemanticTokens, ThemeMode, PIULINK_THEME_CSS,
    PLAN_B_CSS_TOKENS, PLAN_B_GLASS_L0_END, PLAN_B_GLASS_L0_GRADIENT, PLAN_B_GLASS_L0_START,
    PLAN_B_GLASS_L1, PLAN_B_GLASS_L2, PLAN_B_GLASS_L3, PLAN_B_GLASS_L4, PLAN_B_LIGHT_ACCENT,
    PLAN_B_LIGHT_ICE_MIST_GLASS, PLAN_B_RADII, PLAN_B_SEMANTIC, REQUIRED_CSS_TOKENS,
};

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
