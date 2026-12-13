//! Canonical 1:1 Matte Glass Motion & Page-Transition Contract for PiuLink
//! (shared across Windows Desktop, Android, and Linux).

use serde::{Deserialize, Serialize};

/// Plan B IDE Glass motion timing constants (ms / CSS cubic-bezier).
pub const PLAN_B_DRAWER_DURATION_MS: u32 = 220;
pub const PLAN_B_DRAWER_EASING: &str = "cubic-bezier(0.22, 1, 0.36, 1)";
pub const PLAN_B_MODAL_DURATION_MS: u32 = 180;
pub const PLAN_B_TOAST_ENTER_MS: u32 = 180;
pub const PLAN_B_TOAST_HOLD_MS: u32 = 2200;
pub const PLAN_B_SEGMENT_DURATION_MS: u32 = 160;

/// All canonical `--pl-*` motion CSS custom property names.
pub const MOTION_TOKEN_NAMES: &[&str] = &[
    "--pl-ease-spring",
    "--pl-ease-sheet",
    "--pl-ease-out-expo",
    "--pl-dur-page",
    "--pl-dur-modal",
    "--pl-dur-tab",
    "--pl-dur-micro",
];

/// All canonical `pl-*` `@keyframes` names.
pub const KEYFRAME_NAMES: &[&str] = &[
    "pl-page-enter-forward",
    "pl-page-exit-forward",
    "pl-page-enter-back",
    "pl-page-exit-back",
    "pl-modal-backdrop-in",
    "pl-modal-card-in",
    "pl-sheet-slide-up",
    "pl-tab-panel-in",
    "pl-popover-in",
    "pl-toast-in",
    "pl-shimmer",
    "pl-status-pulse",
];

/// Canonical motion utility class names exposed by `PIULINK_MOTION_CSS`.
pub const MOTION_CLASS_NAMES: &[&str] = &[
    "pl-page-forward",
    "pl-page-back",
    "pl-tab-panel",
    "pl-modal-backdrop",
    "pl-modal-card",
    "pl-sheet",
    "pl-popover",
    "pl-interactive",
    "pl-toast",
    "pl-status-dot-live",
    "pl-reduced-motion",
];

/// Navigation direction for page & modal view transitions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NavDirection {
    #[default]
    Forward,
    Back,
}

impl NavDirection {
    /// Returns the canonical page-transition utility class for this direction.
    pub const fn page_class(self) -> &'static str {
        match self {
            Self::Forward => MotionPreset::ForwardPage.class_name(),
            Self::Back => MotionPreset::BackPage.class_name(),
        }
    }

    /// Returns the canonical `MotionPreset` for this navigation direction.
    pub const fn preset(self) -> MotionPreset {
        match self {
            Self::Forward => MotionPreset::ForwardPage,
            Self::Back => MotionPreset::BackPage,
        }
    }
}

/// Canonical motion presets shared 1:1 across Windows, Android, and Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MotionPreset {
    ForwardPage,
    BackPage,
    Modal,
    Sheet,
    TabSwitch,
    Popover,
    CardPress,
    Toast,
}

impl MotionPreset {
    /// Every defined `MotionPreset` variant.
    pub const ALL: &'static [Self] = &[
        Self::ForwardPage,
        Self::BackPage,
        Self::Modal,
        Self::Sheet,
        Self::TabSwitch,
        Self::Popover,
        Self::CardPress,
        Self::Toast,
    ];

    /// Canonical CSS utility class name for this preset.
    pub const fn class_name(self) -> &'static str {
        match self {
            Self::ForwardPage => "pl-page-forward",
            Self::BackPage => "pl-page-back",
            Self::Modal => "pl-modal-card",
            Self::Sheet => "pl-sheet",
            Self::TabSwitch => "pl-tab-panel",
            Self::Popover => "pl-popover",
            Self::CardPress => "pl-interactive",
            Self::Toast => "pl-toast",
        }
    }

    /// Primary `@keyframes` name used by this preset (if keyframe-driven).
    pub const fn keyframe_name(self) -> Option<&'static str> {
        match self {
            Self::ForwardPage => Some("pl-page-enter-forward"),
            Self::BackPage => Some("pl-page-enter-back"),
            Self::Modal => Some("pl-modal-card-in"),
            Self::Sheet => Some("pl-sheet-slide-up"),
            Self::TabSwitch => Some("pl-tab-panel-in"),
            Self::Popover => Some("pl-popover-in"),
            Self::CardPress => None,
            Self::Toast => Some("pl-toast-in"),
        }
    }

    /// Duration CSS token governing this preset.
    pub const fn duration_token(self) -> &'static str {
        match self {
            Self::ForwardPage | Self::BackPage | Self::Sheet => "--pl-dur-page",
            Self::Modal | Self::Toast => "--pl-dur-modal",
            Self::TabSwitch => "--pl-dur-tab",
            Self::Popover | Self::CardPress => "--pl-dur-micro",
        }
    }

    /// Easing CSS token governing this preset.
    pub const fn easing_token(self) -> &'static str {
        match self {
            Self::Sheet => "--pl-ease-sheet",
            Self::ForwardPage
            | Self::BackPage
            | Self::Modal
            | Self::TabSwitch
            | Self::Popover
            | Self::CardPress
            | Self::Toast => "--pl-ease-spring",
        }
    }
}

/// Canonical 1:1 Matte Glass Motion & Page-Transition stylesheet.
///
/// Appended to `PIULINK_THEME_CSS` via `piulink_matte_ui::full_theme_css()` and
/// mirrored 1:1 on Android & Linux so every platform shares identical curves,
/// durations, keyframes, utility classes, and reduced-motion accessibility.
pub const PIULINK_MOTION_CSS: &str = r#"
/* ============================================================================
 * PiuLink Matte Glass — Canonical 1:1 Motion & Page-Transition System
 * ============================================================================ */
:root,
#piulink-demo,
#piulink-app {
  --pl-ease-spring: cubic-bezier(0.22, 1, 0.36, 1);
  --pl-ease-sheet: cubic-bezier(0.32, 0.72, 0, 1);
  --pl-ease-out-expo: cubic-bezier(0.16, 1, 0.3, 1);
  --pl-dur-page: 260ms;
  --pl-dur-modal: 220ms;
  --pl-dur-drawer: 220ms;
  --pl-dur-tab: 200ms;
  --pl-dur-segment: 160ms;
  --pl-dur-micro: 140ms;
  --pl-dur-toast-hold: 2200ms;
}

/* Page & View Navigation Transitions */
@keyframes pl-page-enter-forward {
  from {
    opacity: 0;
    transform: translate3d(24px, 0, 0) scale(0.985);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
}

@keyframes pl-page-exit-forward {
  from {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
  to {
    opacity: 0;
    transform: translate3d(-18px, 0, 0) scale(0.985);
  }
}

@keyframes pl-page-enter-back {
  from {
    opacity: 0;
    transform: translate3d(-24px, 0, 0) scale(0.985);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
}

@keyframes pl-page-exit-back {
  from {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
  to {
    opacity: 0;
    transform: translate3d(18px, 0, 0) scale(0.985);
  }
}

/* Modal Backdrop, Dialog Card & Bottom Sheet */
@keyframes pl-modal-backdrop-in {
  from {
    opacity: 0;
  }
  to {
    opacity: 1;
  }
}

@keyframes pl-modal-card-in {
  from {
    opacity: 0;
    transform: translate3d(0, 12px, 0) scale(0.96);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
}

@keyframes pl-sheet-slide-up {
  from {
    opacity: 0;
    transform: translate3d(0, 28px, 0);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0);
  }
}

@keyframes pl-drawer-slide-in {
  from {
    opacity: 0;
    transform: translate3d(28px, 0, 0);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0);
  }
}

/* Tab Panel, Popover & Toast */
@keyframes pl-tab-panel-in {
  from {
    opacity: 0;
    transform: translate3d(10px, 0, 0);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0);
  }
}

@keyframes pl-popover-in {
  from {
    opacity: 0;
    transform: translate3d(0, -6px, 0) scale(0.96);
  }
  to {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale(1);
  }
}

@keyframes pl-toast-in {
  from {
    opacity: 0;
    transform: translate3d(-50%, 16px, 0) scale(0.97);
  }
  to {
    opacity: 1;
    transform: translate3d(-50%, 0, 0) scale(1);
  }
}

/* Ambient Loading Shimmer & Live Status Pulse */
@keyframes pl-shimmer {
  0% {
    background-position: -200% 0;
  }
  100% {
    background-position: 200% 0;
  }
}

@keyframes pl-status-pulse {
  0%, 100% {
    opacity: 1;
    transform: scale(1);
    box-shadow: 0 0 0 0 rgba(96, 143, 117, 0.42);
  }
  50% {
    opacity: 0.86;
    transform: scale(1.08);
    box-shadow: 0 0 0 5px rgba(96, 143, 117, 0);
  }
}

/* Utility Classes (with ID-qualified peers for #p-overlay / #p-modal / #p-context / #p-toast) */
.pl-page-forward,
#p-home.pl-page-forward,
#p-modal.pl-page-forward {
  animation: pl-page-enter-forward var(--pl-dur-page) var(--pl-ease-spring) both;
  will-change: transform, opacity;
}

.pl-page-back,
#p-home.pl-page-back,
#p-modal.pl-page-back {
  animation: pl-page-enter-back var(--pl-dur-page) var(--pl-ease-spring) both;
  will-change: transform, opacity;
}

.pl-tab-panel {
  animation: pl-tab-panel-in var(--pl-dur-tab) var(--pl-ease-spring) both;
  will-change: transform, opacity;
}

.pl-modal-backdrop,
#p-overlay.pl-modal-backdrop {
  animation: pl-modal-backdrop-in var(--pl-dur-modal) var(--pl-ease-out-expo) both;
}

.pl-modal-card,
#p-modal.pl-modal-card {
  animation: pl-modal-card-in var(--pl-dur-modal) var(--pl-ease-spring) both;
  will-change: transform, opacity;
}

.pl-sheet,
#p-modal.pl-sheet {
  animation: pl-sheet-slide-up var(--pl-dur-page) var(--pl-ease-sheet) both;
  will-change: transform, opacity;
}

.pl-drawer-right {
  animation: pl-drawer-slide-in var(--pl-dur-drawer) var(--pl-ease-spring) both;
  will-change: transform, opacity;
}

.pl-popover,
#p-context.pl-popover {
  animation: pl-popover-in var(--pl-dur-micro) var(--pl-ease-spring) both;
  transform-origin: top right;
  will-change: transform, opacity;
}

.pl-interactive,
#piulink-demo .pl-interactive,
#piulink-app .pl-interactive {
  transition:
    transform var(--pl-dur-micro) var(--pl-ease-spring),
    box-shadow var(--pl-dur-micro) var(--pl-ease-out-expo),
    background var(--pl-dur-micro) ease,
    border-color var(--pl-dur-micro) ease;
}

.pl-interactive:hover:not(:disabled),
#piulink-demo .pl-interactive:hover:not(:disabled),
#piulink-app .pl-interactive:hover:not(:disabled) {
  transform: translateY(-1px);
}

.pl-interactive:active:not(:disabled),
#piulink-demo .pl-interactive:active:not(:disabled),
#piulink-app .pl-interactive:active:not(:disabled) {
  transform: scale(0.975);
}

.pl-toast,
#p-toast.pl-toast {
  animation: pl-toast-in var(--pl-dur-modal) var(--pl-ease-spring) both;
}

.pl-status-dot-live {
  animation: pl-status-pulse 2s var(--pl-ease-out-expo) infinite;
}

/* Reduced Motion Accessibility (OS preference + explicit .pl-reduced-motion toggle) */
@media (prefers-reduced-motion: reduce) {
  :root,
  #piulink-demo,
  #piulink-app {
    --pl-dur-page: 1ms;
    --pl-dur-modal: 1ms;
    --pl-dur-tab: 1ms;
    --pl-dur-micro: 1ms;
  }

  .pl-page-forward,
  .pl-page-back,
  .pl-tab-panel,
  .pl-modal-backdrop,
  .pl-modal-card,
  .pl-sheet,
  .pl-popover,
  .pl-toast,
  .pl-status-dot-live,
  #p-home.pl-page-forward,
  #p-home.pl-page-back,
  #p-modal.pl-page-forward,
  #p-modal.pl-page-back,
  #p-overlay.pl-modal-backdrop,
  #p-modal.pl-modal-card,
  #p-modal.pl-sheet,
  #p-context.pl-popover,
  #p-toast.pl-toast {
    animation: none !important;
    transition: none !important;
    will-change: auto;
  }

  .pl-interactive,
  .pl-interactive:hover:not(:disabled),
  .pl-interactive:active:not(:disabled),
  #piulink-demo .pl-interactive,
  #piulink-demo .pl-interactive:hover:not(:disabled),
  #piulink-demo .pl-interactive:active:not(:disabled),
  #piulink-app .pl-interactive,
  #piulink-app .pl-interactive:hover:not(:disabled),
  #piulink-app .pl-interactive:active:not(:disabled) {
    transition: none !important;
    transform: none !important;
  }
}

.pl-reduced-motion,
.p-reduced-motion,
#piulink-demo.pl-reduced-motion,
#piulink-demo.p-reduced-motion,
#piulink-app.pl-reduced-motion,
#piulink-app.p-reduced-motion {
  --pl-dur-page: 1ms;
  --pl-dur-modal: 1ms;
  --pl-dur-tab: 1ms;
  --pl-dur-micro: 1ms;
}

.pl-reduced-motion *,
.pl-reduced-motion *::before,
.pl-reduced-motion *::after,
.p-reduced-motion *,
.p-reduced-motion *::before,
.p-reduced-motion *::after,
#piulink-demo.pl-reduced-motion *,
#piulink-demo.pl-reduced-motion *::before,
#piulink-demo.pl-reduced-motion *::after,
#piulink-demo.p-reduced-motion *,
#piulink-demo.p-reduced-motion *::before,
#piulink-demo.p-reduced-motion *::after,
#piulink-app.pl-reduced-motion *,
#piulink-app.pl-reduced-motion *::before,
#piulink-app.pl-reduced-motion *::after,
#piulink-app.p-reduced-motion *,
#piulink-app.p-reduced-motion *::before,
#piulink-app.p-reduced-motion *::after {
  animation: none !important;
  transition: none !important;
}

.pl-reduced-motion .pl-interactive:hover:not(:disabled),
.pl-reduced-motion .pl-interactive:active:not(:disabled),
.p-reduced-motion .pl-interactive:hover:not(:disabled),
.p-reduced-motion .pl-interactive:active:not(:disabled) {
  transform: none !important;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_css_contains_all_canonical_tokens() {
        assert!(!PIULINK_MOTION_CSS.is_empty());
        for token in MOTION_TOKEN_NAMES {
            assert!(
                PIULINK_MOTION_CSS.contains(token),
                "missing motion CSS token: {token}"
            );
        }
        assert!(PIULINK_MOTION_CSS.contains("--pl-ease-spring: cubic-bezier(0.22, 1, 0.36, 1)"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-ease-sheet: cubic-bezier(0.32, 0.72, 0, 1)"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-ease-out-expo: cubic-bezier(0.16, 1, 0.3, 1)"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-dur-page: 260ms"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-dur-modal: 220ms"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-dur-tab: 200ms"));
        assert!(PIULINK_MOTION_CSS.contains("--pl-dur-micro: 140ms"));
    }

    #[test]
    fn motion_css_contains_all_canonical_keyframes() {
        for kf in KEYFRAME_NAMES {
            let needle = format!("@keyframes {kf}");
            assert!(
                PIULINK_MOTION_CSS.contains(&needle),
                "missing motion @keyframes: {kf}"
            );
        }
    }

    #[test]
    fn motion_css_contains_all_utility_classes_and_reduced_motion() {
        for cls in MOTION_CLASS_NAMES {
            let needle = format!(".{cls}");
            assert!(
                PIULINK_MOTION_CSS.contains(&needle),
                "missing motion utility class: .{cls}"
            );
        }
        assert!(PIULINK_MOTION_CSS.contains("scale(0.975)"));
        assert!(PIULINK_MOTION_CSS.contains("@media (prefers-reduced-motion: reduce)"));
        assert!(PIULINK_MOTION_CSS.contains(".pl-reduced-motion"));
        assert!(PIULINK_MOTION_CSS.contains(".p-reduced-motion"));
        assert!(PIULINK_MOTION_CSS.contains("#p-modal.pl-page-forward,\n  #p-modal.pl-page-back,"));
    }

    #[test]
    fn motion_presets_map_to_valid_classes_tokens_and_keyframes() {
        assert_eq!(MotionPreset::ALL.len(), 8);
        for &preset in MotionPreset::ALL {
            let cls = preset.class_name();
            assert!(
                MOTION_CLASS_NAMES.contains(&cls),
                "preset {preset:?} class .{cls} not in MOTION_CLASS_NAMES"
            );
            assert!(
                MOTION_TOKEN_NAMES.contains(&preset.duration_token()),
                "preset {preset:?} duration token missing"
            );
            assert!(
                MOTION_TOKEN_NAMES.contains(&preset.easing_token()),
                "preset {preset:?} easing token missing"
            );
            if let Some(kf) = preset.keyframe_name() {
                assert!(
                    KEYFRAME_NAMES.contains(&kf),
                    "preset {preset:?} keyframe {kf} not in KEYFRAME_NAMES"
                );
            }
        }
        assert_eq!(NavDirection::Forward.page_class(), "pl-page-forward");
        assert_eq!(NavDirection::Back.page_class(), "pl-page-back");
        assert_eq!(NavDirection::Forward.preset(), MotionPreset::ForwardPage);
        assert_eq!(NavDirection::Back.preset(), MotionPreset::BackPage);
    }
}
