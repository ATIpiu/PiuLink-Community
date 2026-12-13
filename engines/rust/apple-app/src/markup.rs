use std::collections::BTreeMap;

const MATTE_WORKSPACE_HTML: &str =
    include_str!("../../../../apps/macos-client/src/PiuLink.Mac/MatteWorkspace.html");

/// Plan B · 现代 IDE 质感毛玻璃 (Modern IDE Frosted Glass) CSS elevation & token layer.
/// Layers L0-L4 glass elevation, semantic tokens, Bento Glass Cockpit layout,
/// right-side live stream drawer, 2.2s top toast pill, and responsive breakpoints
/// (`1120px` / `1200px` / `< 920px`) cleanly on top of the canonical Matte Glass theme.
pub const PLAN_B_IDE_GLASS_CSS: &str = r#"
/* ===== Plan B · 现代 IDE 质感毛玻璃 (L0–L4 Elevation & Semantic Tokens) ===== */
#piulink-demo {
  /* Light Ice-Mist Glass defaults */
  --pl-accent-glacier: #234B53;
  --pl-accent-on: #FFFFFF;
  --pl-surface-control: rgba(35, 75, 83, 0.08);
  --pl-border-hairline: rgba(35, 75, 83, 0.12);
  --pl-text-primary: #1B2C32;
  --pl-text-secondary: #536972;
  --pl-ok: #16A34A;
  --pl-ok-bg: rgba(74, 222, 128, 0.16);
  --pl-warn: #D97706;
  --pl-warn-bg: rgba(251, 191, 36, 0.16);
  --pl-danger: #DC2626;
  --pl-danger-bg: rgba(248, 113, 113, 0.16);

  /* Light L0–L4 Glass tokens */
  --pl-l0-bg: radial-gradient(circle at 20% 16%, #E8F2F4 0%, #DCE8EC 55%, #EFF3F4 100%);
  --pl-l1-bg: rgba(255, 255, 255, 0.72);
  --pl-l1-blur: 32px;
  --pl-l1-border: rgba(255, 255, 255, 0.65);
  --pl-l1-highlight: rgba(255, 255, 255, 0.88);
  --pl-l1-shadow: 0 24px 64px rgba(24, 46, 54, 0.12);

  /* L2 Live stream drawer always defaults to deep mist glass to avoid bright glare */
  --pl-l2-bg: rgba(22, 30, 36, 0.78);
  --pl-l2-blur: 36px;
  --pl-l2-border: rgba(255, 255, 255, 0.16);
  --pl-l2-shadow: 0 20px 56px rgba(0, 0, 0, 0.55);

  --pl-l3-bg: rgba(255, 255, 255, 0.86);
  --pl-l3-blur: 28px;
  --pl-l3-border: rgba(255, 255, 255, 0.72);
  --pl-l3-shadow: 0 16px 40px rgba(20, 40, 48, 0.18);

  --pl-l4-bg: rgba(20, 28, 34, 0.72);
  --pl-l4-blur: 20px;
  --pl-l4-border: rgba(255, 255, 255, 0.12);
  --pl-l4-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);

  /* Sync legacy Matte variables to Plan B light ice-mist */
  --accent: #234B53;
  --piu-primary: #234B53;
  --piu-primary-hover: #1B3B42;
  --piu-on-primary: #FFFFFF;
  --piu-focus: #234B53;
  --piu-glass: rgba(255, 255, 255, 0.72);
  --piu-glass-soft: rgba(255, 255, 255, 0.56);
  --piu-glass-hover: rgba(255, 255, 255, 0.86);
  --piu-glass-edge: rgba(255, 255, 255, 0.65);
  --piu-blur: 32px;
}

#piulink-demo[data-piu-theme="dark"] {
  --pl-accent-glacier: #8EC5D0;
  --pl-accent-on: #0F1C22;
  --pl-surface-control: rgba(255, 255, 255, 0.08);
  --pl-border-hairline: rgba(255, 255, 255, 0.07);
  --pl-text-primary: #F1F5F9;
  --pl-text-secondary: #8DA1B0;
  --pl-ok: #4ADE80;
  --pl-ok-bg: rgba(74, 222, 128, 0.14);
  --pl-warn: #FBBF24;
  --pl-warn-bg: rgba(251, 191, 36, 0.14);
  --pl-danger: #F87171;
  --pl-danger-bg: rgba(248, 113, 113, 0.16);

  --pl-l0-bg: radial-gradient(circle at 22% 18%, #16222B 0%, #0E151B 70%, #0A1015 100%);
  --pl-l1-bg: rgba(24, 32, 38, 0.74);
  --pl-l1-blur: 32px;
  --pl-l1-border: rgba(255, 255, 255, 0.14);
  --pl-l1-highlight: rgba(255, 255, 255, 0.22);
  --pl-l1-shadow: 0 24px 64px rgba(0, 0, 0, 0.45);

  --pl-l2-bg: rgba(22, 30, 36, 0.78);
  --pl-l2-blur: 36px;
  --pl-l2-border: rgba(255, 255, 255, 0.16);
  --pl-l2-shadow: 0 20px 56px rgba(0, 0, 0, 0.55);

  --pl-l3-bg: rgba(28, 37, 44, 0.88);
  --pl-l3-blur: 28px;
  --pl-l3-border: rgba(255, 255, 255, 0.18);
  --pl-l3-shadow: 0 16px 40px rgba(0, 0, 0, 0.60);

  --pl-l4-bg: rgba(20, 28, 34, 0.72);
  --pl-l4-blur: 20px;
  --pl-l4-border: rgba(255, 255, 255, 0.12);
  --pl-l4-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);

  --piu-bg: #0E151B;
  --piu-bg-cool: #16222B;
  --piu-bg-warm: #131C23;
  --ink: #F1F5F9;
  --muted: #8DA1B0;
  --line: rgba(255, 255, 255, 0.07);
  --accent: #8EC5D0;
  --piu-primary: #8EC5D0;
  --piu-primary-hover: #A4D4DE;
  --piu-on-primary: #0F1C22;
  --piu-focus: #8EC5D0;
  --piu-glass: rgba(24, 32, 38, 0.74);
  --piu-glass-soft: rgba(255, 255, 255, 0.08);
  --piu-glass-hover: rgba(255, 255, 255, 0.13);
  --piu-glass-edge: rgba(255, 255, 255, 0.14);
  --piu-surface-elevated: rgba(28, 37, 44, 0.94);
  --piu-input-bg: rgba(14, 21, 27, 0.74);
  --piu-input-border: rgba(255, 255, 255, 0.14);
  --piu-btn-secondary-bg: rgba(255, 255, 255, 0.08);
  --piu-btn-secondary-hover: rgba(255, 255, 255, 0.14);
  --piu-btn-secondary-border: rgba(255, 255, 255, 0.14);
  --piu-error: #F87171;
  --piu-error-bg: rgba(248, 113, 113, 0.16);
  --piu-error-border: rgba(248, 113, 113, 0.30);
  --piu-shadow: 0 24px 64px rgba(0, 0, 0, 0.45);
  --piu-window-wash: radial-gradient(circle at 22% 18%, rgba(22, 34, 43, 0.62) 0%, rgba(14, 21, 27, 0.72) 72%);
  --piu-solid-window: #0E151B;
  --piu-solid-card: #182026;
  --piu-solid-modal: #1C252C;
  --piu-blur: 32px;
}

@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] {
    --pl-accent-glacier: #8EC5D0;
    --pl-accent-on: #0F1C22;
    --pl-surface-control: rgba(255, 255, 255, 0.08);
    --pl-border-hairline: rgba(255, 255, 255, 0.07);
    --pl-text-primary: #F1F5F9;
    --pl-text-secondary: #8DA1B0;
    --pl-ok: #4ADE80;
    --pl-ok-bg: rgba(74, 222, 128, 0.14);
    --pl-warn: #FBBF24;
    --pl-warn-bg: rgba(251, 191, 36, 0.14);
    --pl-danger: #F87171;
    --pl-danger-bg: rgba(248, 113, 113, 0.16);

    --pl-l0-bg: radial-gradient(circle at 22% 18%, #16222B 0%, #0E151B 70%, #0A1015 100%);
    --pl-l1-bg: rgba(24, 32, 38, 0.74);
    --pl-l1-blur: 32px;
    --pl-l1-border: rgba(255, 255, 255, 0.14);
    --pl-l1-highlight: rgba(255, 255, 255, 0.22);
    --pl-l1-shadow: 0 24px 64px rgba(0, 0, 0, 0.45);

    --pl-l3-bg: rgba(28, 37, 44, 0.88);
    --pl-l3-blur: 28px;
    --pl-l3-border: rgba(255, 255, 255, 0.18);
    --pl-l3-shadow: 0 16px 40px rgba(0, 0, 0, 0.60);

    --piu-bg: #0E151B;
    --piu-bg-cool: #16222B;
    --piu-bg-warm: #131C23;
    --ink: #F1F5F9;
    --muted: #8DA1B0;
    --line: rgba(255, 255, 255, 0.07);
    --accent: #8EC5D0;
    --piu-primary: #8EC5D0;
    --piu-primary-hover: #A4D4DE;
    --piu-on-primary: #0F1C22;
    --piu-focus: #8EC5D0;
    --piu-glass: rgba(24, 32, 38, 0.74);
    --piu-glass-soft: rgba(255, 255, 255, 0.08);
    --piu-glass-hover: rgba(255, 255, 255, 0.13);
    --piu-glass-edge: rgba(255, 255, 255, 0.14);
    --piu-surface-elevated: rgba(28, 37, 44, 0.94);
    --piu-input-bg: rgba(14, 21, 27, 0.74);
    --piu-input-border: rgba(255, 255, 255, 0.14);
    --piu-btn-secondary-bg: rgba(255, 255, 255, 0.08);
    --piu-btn-secondary-hover: rgba(255, 255, 255, 0.14);
    --piu-btn-secondary-border: rgba(255, 255, 255, 0.14);
    --piu-error: #F87171;
    --piu-error-bg: rgba(248, 113, 113, 0.16);
    --piu-error-border: rgba(248, 113, 113, 0.30);
    --piu-shadow: 0 24px 64px rgba(0, 0, 0, 0.45);
    --piu-window-wash: radial-gradient(circle at 22% 18%, rgba(22, 34, 43, 0.62) 0%, rgba(14, 21, 27, 0.72) 72%);
    --piu-solid-window: #0E151B;
    --piu-solid-card: #182026;
    --piu-solid-modal: #1C252C;
    --piu-blur: 32px;
  }
}

/* L0 Canvas Backdrop */
#piulink-demo #p-stage { background: var(--pl-l0-bg); }
#piulink-demo[data-piu-theme="dark"] .p-wallpaper {
  background: radial-gradient(circle at 22% 18%, #16222B 0%, #0E151B 70%, #0A1015 100%);
}
@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] .p-wallpaper {
    background: radial-gradient(circle at 22% 18%, #16222B 0%, #0E151B 70%, #0A1015 100%);
  }
}

/* L1 Primary Glass Panels (Home cards, Bento Cockpit tiles, Settings panels) */
#piulink-demo .p-hero-card,
#piulink-demo .p-host-home-card,
#piulink-demo .p-empty,
#piulink-demo .p-device-card,
#piulink-demo .p-bento-card,
#piulink-demo .p-cockpit-status-bar {
  background: var(--pl-l1-bg);
  -webkit-backdrop-filter: blur(var(--pl-l1-blur));
  backdrop-filter: blur(var(--pl-l1-blur));
  border: 1px solid var(--pl-l1-border);
  border-top-color: var(--pl-l1-highlight);
  border-left-color: var(--pl-l1-highlight);
  box-shadow: var(--pl-l1-shadow), inset 0 1px 0 var(--pl-l1-highlight);
}

/* L3 Centered Modals & Popovers */
#piulink-demo #p-modal {
  background: var(--pl-l3-bg);
  -webkit-backdrop-filter: blur(var(--pl-l3-blur));
  backdrop-filter: blur(var(--pl-l3-blur));
  border: 1px solid var(--pl-l3-border);
  border-top-color: var(--pl-l1-highlight);
  box-shadow: var(--pl-l3-shadow);
  border-radius: 20px;
}
#piulink-demo #p-modal.p-modal-confirm {
  width: min(380px, 100%);
  border-radius: 20px;
}
#piulink-demo #p-modal.p-modal-qr {
  width: min(320px, 100%);
  border-radius: 20px;
}
#piulink-demo .p-qr-modal-frame,
#piulink-demo .p-qr-inline-frame {
  border-radius: 14px;
}
#piulink-demo #p-context,
#piulink-demo .p-settings-popover {
  background: var(--pl-l3-bg);
  -webkit-backdrop-filter: blur(var(--pl-l3-blur));
  backdrop-filter: blur(var(--pl-l3-blur));
  border: 1px solid var(--pl-l3-border);
  box-shadow: var(--pl-l3-shadow);
  border-radius: 16px;
  padding: 6px;
}
#piulink-demo .p-menu-item,
#piulink-demo .p-settings-pop-item {
  min-height: 38px;
  border-radius: 10px;
}

/* L2 Right-Side Live Stream Floating Glass Drawer (always deep mist glass) */
#piulink-demo #p-overlay.is-drawer-overlay {
  align-items: stretch;
  justify-content: flex-end;
  padding: 16px;
  background: rgba(10, 16, 21, 0.36);
}
#piulink-demo #p-modal.p-modal-drawer {
  width: clamp(420px, 42%, 560px);
  max-width: calc(100vw - 32px);
  height: calc(100vh - 32px);
  max-height: none;
  border-radius: 22px;
  background: var(--pl-l2-bg);
  -webkit-backdrop-filter: blur(var(--pl-l2-blur));
  backdrop-filter: blur(var(--pl-l2-blur));
  border: 1px solid var(--pl-l2-border);
  border-top-color: rgba(255, 255, 255, 0.22);
  border-left-color: rgba(255, 255, 255, 0.20);
  box-shadow: var(--pl-l2-shadow);
  color: #F1F5F9;
  --ink: #F1F5F9;
  --muted: #8DA1B0;
  --line: rgba(255, 255, 255, 0.07);
  --accent: #8EC5D0;
  --piu-primary: #8EC5D0;
  --piu-on-primary: #0F1C22;
  --piu-glass-soft: rgba(255, 255, 255, 0.08);
  --piu-glass-hover: rgba(255, 255, 255, 0.14);
  --piu-glass-edge: rgba(255, 255, 255, 0.14);
  --piu-input-bg: rgba(14, 21, 27, 0.72);
  animation: pl-drawer-in 220ms cubic-bezier(0.22, 1, 0.36, 1) both;
}
@keyframes pl-drawer-in {
  from { opacity: 0; transform: translateX(28px); }
  to { opacity: 1; transform: translateX(0); }
}

/* L4 Top Toast Pill (2.2s auto-fade, non-blocking) */
@keyframes pl-toast-in {
  from { opacity: 0; transform: translate(-50%, -12px); }
  to { opacity: 1; transform: translate(-50%, 0); }
}
#piulink-demo #p-toast {
  top: 14px;
  bottom: auto;
  left: 50%;
  transform: translate(-50%, 0);
  min-height: 34px;
  padding: 6px 16px;
  border-radius: 999px;
  background: var(--pl-l4-bg);
  -webkit-backdrop-filter: blur(var(--pl-l4-blur));
  backdrop-filter: blur(var(--pl-l4-blur));
  border: 1px solid var(--pl-l4-border);
  box-shadow: var(--pl-l4-shadow);
  color: #F1F5F9;
  font-size: 12.5px;
  font-weight: 500;
  pointer-events: none;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  animation: pl-toast-in 180ms cubic-bezier(0.22, 1, 0.36, 1) both;
}

/* Plan B Control Dimensions & Semantic Badges */
#piulink-demo .p-btn {
  border-radius: 999px;
  min-height: 38px;
}
#piulink-demo .p-btn.p-compact-pill {
  min-height: 28px;
  border-radius: 999px;
}
#piulink-demo .p-icon-button {
  width: 36px;
  height: 36px;
  min-height: 36px;
  border-radius: 50%;
}
#piulink-demo .p-field,
#piulink-demo select.p-field {
  min-height: 38px;
  border-radius: 12px;
}
#piulink-demo .p-field:focus,
#piulink-demo select.p-field:focus {
  border: 1.5px solid var(--pl-accent-glacier);
  box-shadow: 0 0 0 3px rgba(142, 197, 208, 0.22);
}
#piulink-demo .p-segmented,
#piulink-demo .p-scope-switch {
  border-radius: 999px;
  min-height: 32px;
  padding: 3px;
  background: var(--pl-surface-control);
  border: 1px solid var(--pl-border-hairline);
}
#piulink-demo .p-seg-btn,
#piulink-demo .p-scope-btn {
  border-radius: 999px;
  min-height: 26px;
  transition: background 160ms ease, color 160ms ease, transform 160ms ease;
}
#piulink-demo .p-switch {
  width: 42px;
  height: 22px;
  border-radius: 999px;
}
#piulink-demo .p-switch::after {
  width: 16px;
  height: 16px;
  top: 3px;
  left: 3px;
}
#piulink-demo .p-switch:checked::after {
  transform: translateX(20px);
}
#piulink-demo .p-host-dot.is-running,
#piulink-demo .p-dot.online { background: var(--pl-ok); }
#piulink-demo .p-host-dot.is-changing,
#piulink-demo .p-dot.pending { background: var(--pl-warn); }
#piulink-demo .p-host-dot.is-error { background: var(--pl-danger); }
#piulink-demo .p-badge-ok { background: var(--pl-ok-bg); color: var(--pl-ok); }
#piulink-demo .p-badge-warn { background: var(--pl-warn-bg); color: var(--pl-warn); }
#piulink-demo .p-badge-danger { background: var(--pl-danger-bg); color: var(--pl-danger); }

/* In-Window Bento Glass Cockpit Layout (Home <-> Host Cockpit seamless switch) */
#piulink-demo .p-home-shell,
#piulink-demo .p-cockpit-shell {
  width: 100%;
  max-width: 1120px;
  margin: 0 auto;
}
#piulink-demo .p-cockpit-shell {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding-bottom: 12px;
}
#piulink-demo .p-cockpit-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
#piulink-demo .p-cockpit-title {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
#piulink-demo .p-cockpit-title h2 {
  font-size: 18px;
  font-weight: 650;
  letter-spacing: -0.01em;
}
#piulink-demo .p-cockpit-status-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 12px 16px;
  border-radius: 18px;
}
#piulink-demo .p-bento-grid {
  display: grid;
  grid-template-columns: minmax(0, 48%) minmax(0, 52%);
  gap: 14px;
  align-items: start;
}
#piulink-demo .p-bento-col {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
}
#piulink-demo .p-bento-card {
  border-radius: 20px;
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}
#piulink-demo .p-bento-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-bottom: 8px;
  border-bottom: 1px solid var(--pl-border-hairline);
}
#piulink-demo .p-bento-card-head strong {
  font-size: 13.5px;
  font-weight: 650;
  color: var(--ink);
}
#piulink-demo .p-cockpit-tabs-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
#piulink-demo .p-cockpit-back-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 0 14px;
  min-height: 34px;
  border-radius: 999px;
  background: var(--pl-surface-control);
  border: 1px solid var(--pl-l1-border);
  color: var(--ink);
  font-size: 12.5px;
  font-weight: 600;
}
#piulink-demo .p-cockpit-back-btn:hover {
  background: var(--piu-glass-hover);
}

/* Ultrawide Desktop (21:9 / 32:9): cap content container at 1200px */
@media (min-width: 1920px) {
  #piulink-demo .p-home-shell,
  #piulink-demo .p-cockpit-shell {
    max-width: 1200px;
  }
  #piulink-demo #p-modal.p-modal-drawer {
    max-width: 560px;
  }
}

/* Narrow Desktop / Split Screen (< 920px): single-column Bento & adaptive 75% drawer */
@media (max-width: 920px) {
  #piulink-demo .p-bento-grid,
  #piulink-demo .p-home-top {
    grid-template-columns: 1fr;
  }
  #piulink-demo #p-modal.p-modal-drawer {
    width: 75vw;
    min-width: 280px;
    max-width: calc(100vw - 24px);
  }
  #piulink-demo #p-footer {
    flex-wrap: wrap;
    gap: 8px;
  }
  #piulink-demo .p-community-strip {
    flex-wrap: wrap;
  }
}

/* Solid mode fallback for Plan B surfaces */
#piulink-demo.p-solid .p-bento-card,
#piulink-demo.p-solid .p-cockpit-status-bar {
  background: var(--piu-solid-card);
  -webkit-backdrop-filter: none;
  backdrop-filter: none;
}
#piulink-demo.p-solid #p-modal.p-modal-drawer {
  background: #161E24;
  -webkit-backdrop-filter: none;
  backdrop-filter: none;
}
"#;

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
    let mut css = piulink_matte_ui::full_theme_css();
    css.push_str(PLAN_B_IDE_GLASS_CSS);
    Ok(css)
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
