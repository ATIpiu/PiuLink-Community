use super::*;

#[test]
fn theme_css_contains_all_core_tokens_and_themes() {
    assert!(!PIULINK_THEME_CSS.is_empty());
    for token in REQUIRED_CSS_TOKENS {
        assert!(
            PIULINK_THEME_CSS.contains(token),
            "missing Matte Glass CSS token: {token}"
        );
    }
    assert!(PIULINK_THEME_CSS.contains("#piulink-demo"));
    assert!(PIULINK_THEME_CSS.contains("#piulink-app"));
    assert!(PIULINK_THEME_CSS.contains(r#"#piulink-demo[data-piu-theme="dark"]"#));
    assert!(PIULINK_THEME_CSS.contains(r#"#piulink-app[data-piu-theme="dark"]"#));
    assert!(PIULINK_THEME_CSS.contains(r#"#piulink-demo[data-piu-theme="system"]"#));
    assert!(PIULINK_THEME_CSS.contains(r#"#piulink-app[data-piu-theme="system"]"#));
    assert!(PIULINK_THEME_CSS.contains("@media (prefers-color-scheme: dark)"));
    assert!(PIULINK_THEME_CSS.contains("backdrop-filter:"));
    // Legacy duplicate keyframes and reduced-motion rules are deduplicated into motion.rs.
    assert!(!PIULINK_THEME_CSS.contains("@keyframes p-matte-fade"));
    assert!(!PIULINK_THEME_CSS.contains("@keyframes p-matte-sheet"));
    assert!(!PIULINK_THEME_CSS.contains("@keyframes p-toast-in"));
    assert!(!PIULINK_THEME_CSS.contains(".p-reduced-motion"));
}

#[test]
fn theme_mode_attr_roundtrip() {
    assert_eq!(ThemeMode::System.as_attr(), "system");
    assert_eq!(ThemeMode::Light.as_attr(), "light");
    assert_eq!(ThemeMode::Dark.as_attr(), "dark");
    assert_eq!(ThemeMode::from_str_lossy("DARK"), ThemeMode::Dark);
    assert_eq!(ThemeMode::from_str_lossy(" light "), ThemeMode::Light);
    assert_eq!(ThemeMode::from_str_lossy("unknown"), ThemeMode::System);
}

#[test]
fn plan_b_ide_glass_tokens_and_responsive_breakpoints_present() {
    for token in PLAN_B_CSS_TOKENS {
        assert!(
            PIULINK_THEME_CSS.contains(token),
            "missing Plan B CSS token: {token}"
        );
    }
    assert_eq!(PLAN_B_GLASS_L0_START, "#0E151B");
    assert_eq!(PLAN_B_GLASS_L0_END, "#16222B");
    assert_eq!(PLAN_B_GLASS_L1.blur_px, 32);
    assert_eq!(PLAN_B_GLASS_L2.blur_px, 36);
    assert_eq!(PLAN_B_GLASS_L3.blur_px, 28);
    assert_eq!(PLAN_B_GLASS_L4.blur_px, 20);
    assert_eq!(PLAN_B_LIGHT_ICE_MIST_GLASS.bg, "rgba(255, 255, 255, 0.72)");
    assert_eq!(PLAN_B_LIGHT_ACCENT, "#234B53");
    assert_eq!(PLAN_B_SEMANTIC.accent_glacier, "#8EC5D0");
    assert_eq!(PLAN_B_SEMANTIC.on_accent_glacier, "#0F1C22");
    assert_eq!(PLAN_B_SEMANTIC.text_primary, "#F1F5F9");
    assert_eq!(PLAN_B_SEMANTIC.text_secondary, "#B8CBD9");
    assert_eq!(PLAN_B_SEMANTIC.ok, "#4ADE80");
    assert_eq!(PLAN_B_SEMANTIC.warn, "#FBBF24");
    assert_eq!(PLAN_B_SEMANTIC.danger, "#F87171");
    assert_eq!(PLAN_B_RADII.drawer_px, 22);
    assert_eq!(PLAN_B_RADII.modal_px, 20);
    assert!(PIULINK_THEME_CSS.contains("--piu-max-content: 1120px"));
    assert!(PIULINK_THEME_CSS.contains("--piu-max-content: 1200px"));
    assert!(PIULINK_THEME_CSS.contains("@media (max-width: 920px)"));
    assert!(PIULINK_THEME_CSS.contains(".p-bento-grid"));
    assert!(PIULINK_THEME_CSS.contains(".p-cockpit-shell"));
    assert!(PIULINK_THEME_CSS.contains(".p-stream-quick-dock"));
    assert!(PIULINK_THEME_CSS.contains(".p-stream-bento-card"));
    assert!(PIULINK_THEME_CSS.contains(".p-stream-exit-pill"));
}
