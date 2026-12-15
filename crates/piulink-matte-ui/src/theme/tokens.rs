/// Plan B IDE Glass elevation surface specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlassElevationLevel {
    pub bg: &'static str,
    pub blur_px: u16,
    pub edge: &'static str,
    pub shadow: &'static str,
}

/// Plan B L0 canvas background gradient endpoints (deep IDE teal-mist).
pub const PLAN_B_GLASS_L0_START: &str = "#0E151B";
pub const PLAN_B_GLASS_L0_END: &str = "#16222B";
pub const PLAN_B_GLASS_L0_GRADIENT: &str =
    "radial-gradient(ellipse at 24% 18%, #16222B 0%, #0E151B 72%)";

/// Plan B L1 primary glass panel (desktop main cards, settings cockpit, mobile device cards).
pub const PLAN_B_GLASS_L1: GlassElevationLevel = GlassElevationLevel {
    bg: "rgba(22, 34, 43, 0.78)",
    blur_px: 32,
    edge: "rgba(255, 255, 255, 0.14)",
    shadow: "0 24px 64px rgba(0, 0, 0, 0.45)",
};

/// Plan B L2 in-stream floating control drawer (Mist-Teal IDE glass).
pub const PLAN_B_GLASS_L2: GlassElevationLevel = GlassElevationLevel {
    bg: "rgba(22, 34, 43, 0.86)",
    blur_px: 36,
    edge: "rgba(255, 255, 255, 0.14)",
    shadow: "0 20px 56px rgba(0, 0, 0, 0.55)",
};

/// Plan B L3 centered modal / QR overlay / dropdown popover (`#1C2A33` Mist-Teal glass).
pub const PLAN_B_GLASS_L3: GlassElevationLevel = GlassElevationLevel {
    bg: "rgba(28, 42, 51, 0.90)",
    blur_px: 28,
    edge: "rgba(255, 255, 255, 0.18)",
    shadow: "0 16px 40px rgba(0, 0, 0, 0.60)",
};

/// Plan B L4 lightweight Toast pill / stream HUD (`#0E151B` deep Mist-Teal glass).
pub const PLAN_B_GLASS_L4: GlassElevationLevel = GlassElevationLevel {
    bg: "rgba(14, 21, 27, 0.78)",
    blur_px: 20,
    edge: "rgba(255, 255, 255, 0.14)",
    shadow: "0 8px 24px rgba(0, 0, 0, 0.35)",
};

/// Plan B Light Ice-Mist glass surface & deep teal accent for light home mode.
pub const PLAN_B_LIGHT_ICE_MIST_GLASS: GlassElevationLevel = GlassElevationLevel {
    bg: "rgba(255, 255, 255, 0.72)",
    blur_px: 32,
    edge: "rgba(255, 255, 255, 0.65)",
    shadow: "0 24px 64px rgba(30, 58, 65, 0.12)",
};
pub const PLAN_B_LIGHT_ACCENT: &str = "#234B53";

/// Plan B semantic color tokens (dark IDE glass default).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlanBSemanticTokens {
    pub accent_glacier: &'static str,
    pub on_accent_glacier: &'static str,
    pub surface_control: &'static str,
    pub border_hairline: &'static str,
    pub text_primary: &'static str,
    pub text_secondary: &'static str,
    pub ok: &'static str,
    pub ok_bg: &'static str,
    pub warn: &'static str,
    pub warn_bg: &'static str,
    pub danger: &'static str,
    pub danger_bg: &'static str,
}

pub const PLAN_B_SEMANTIC: PlanBSemanticTokens = PlanBSemanticTokens {
    accent_glacier: "#8EC5D0",
    on_accent_glacier: "#0F1C22",
    surface_control: "rgba(28, 42, 51, 0.76)",
    border_hairline: "rgba(255, 255, 255, 0.094)",
    text_primary: "#F1F5F9",
    text_secondary: "#B8CBD9",
    ok: "#4ADE80",
    ok_bg: "rgba(74, 222, 128, 0.14)",
    warn: "#FBBF24",
    warn_bg: "rgba(251, 191, 36, 0.14)",
    danger: "#F87171",
    danger_bg: "rgba(248, 113, 113, 0.16)",
};

/// Plan B canonical component corner radii (px).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlanBRadii {
    pub panel_px: u16,
    pub drawer_px: u16,
    pub modal_px: u16,
    pub tile_px: u16,
    pub popover_px: u16,
    pub input_px: u16,
    pub pill_px: u16,
}

pub const PLAN_B_RADII: PlanBRadii = PlanBRadii {
    panel_px: 24,
    drawer_px: 22,
    modal_px: 20,
    tile_px: 18,
    popover_px: 16,
    input_px: 12,
    pill_px: 999,
};

/// Shared Matte Glass theme mode attribute values (`data-piu-theme`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// Returns the `data-piu-theme` HTML attribute value.
    pub const fn as_attr(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Parses a stored or serialized theme string, defaulting to `ThemeMode::System`.
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}
