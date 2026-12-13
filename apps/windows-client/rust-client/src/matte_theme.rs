//! Re-exports the shared PiuLink Matte Glass (Plan B IDE Glass) CSS design system & canonical motion contract from `piulink-matte-ui`.

#[allow(unused_imports)]
pub use piulink_matte_ui::full_theme_css;
#[allow(unused_imports)]
pub use piulink_matte_ui::motion::{
    MotionPreset, NavDirection, KEYFRAME_NAMES, MOTION_CLASS_NAMES, MOTION_TOKEN_NAMES,
    PIULINK_MOTION_CSS, PLAN_B_DRAWER_DURATION_MS, PLAN_B_DRAWER_EASING, PLAN_B_MODAL_DURATION_MS,
    PLAN_B_SEGMENT_DURATION_MS, PLAN_B_TOAST_ENTER_MS, PLAN_B_TOAST_HOLD_MS,
};
#[allow(unused_imports)]
pub use piulink_matte_ui::theme::{
    GlassElevationLevel, PlanBRadii, PlanBSemanticTokens, PIULINK_THEME_CSS, PLAN_B_CSS_TOKENS,
    PLAN_B_GLASS_L0_END, PLAN_B_GLASS_L0_GRADIENT, PLAN_B_GLASS_L0_START, PLAN_B_GLASS_L1,
    PLAN_B_GLASS_L2, PLAN_B_GLASS_L3, PLAN_B_GLASS_L4, PLAN_B_LIGHT_ACCENT,
    PLAN_B_LIGHT_ICE_MIST_GLASS, PLAN_B_RADII, PLAN_B_SEMANTIC,
};
