//! V6.6 Design Language CSS overrides & layout classes for Windows PiuLink.
//!
//! Appended onto `piulink_matte_ui::full_theme_css()` inside `FULL_MATTE_CSS` so all
//! canonical motion tokens/keyframes/classes and Plan B compatibility tokens stay intact
//! while every visual surface, color token, radius, hairline, top bar, home grid,
//! file transfer page, and 3-scope Annotated Section Grid (`.v6-sec-row` / `.sec-row`)
//! matches V6.6 1:1 in both Light and Dark themes.

pub(super) const V66_DESIGN_CSS: &str = r#"
/* ==========================================================================
   PiuLink V6.6 Design Tokens (Light & Dark — 1:1 from design-tokens.json)
   ========================================================================== */
#piulink-demo,
#piulink-demo[data-piu-theme="light"] {
    color-scheme: light;
    --v6-font: -apple-system, BlinkMacSystemFont, "Segoe UI Variable Text", "Segoe UI", "PingFang SC", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif;
    --v6-ease: cubic-bezier(.16, .9, .29, 1);

    --v6-bg: #f5f7fb;
    --v6-paper: #ffffff;
    --v6-soft: #f1f4f9;
    --v6-glass: #ffffffeb;
    --v6-text: #182238;
    --v6-sub: #5d6c82;
    --v6-mute: #718096;
    --v6-line: #e5eaf1;
    --v6-hover: #edf1f9;
    --v6-blue: #315fdf;
    --v6-primary: #3261e7;
    --v6-primary-hover: #244ece;
    --v6-tint: #edf3ff;
    --v6-live: #087f60;
    --v6-mint: #e2f6ed;
    --v6-warn: #ab600c;
    --v6-sand: #fff3df;
    --v6-red: #c7424b;
    --v6-rose: #fff0ef;
    --v6-shadow: 0 3px 9px rgba(22, 44, 83, .025), 0 1px 3px rgba(22, 44, 83, .018);
    --v6-veil: #16254447;
    --v6-knob: #c6cfde;

    /* Bridge legacy theme variables so all modals & popovers inherit V6.6 seamlessly */
    --bg: var(--v6-bg);
    --surface: var(--v6-paper);
    --ink: var(--v6-text);
    --muted: var(--v6-sub);
    --line: var(--v6-line);
    --accent: var(--v6-primary);
    --piu-bg: var(--v6-bg);
    --piu-surface: var(--v6-paper);
    --piu-glass: var(--v6-paper);
    --piu-glass-soft: var(--v6-soft);
    --piu-glass-edge: var(--v6-line);
    --piu-input-bg: var(--v6-paper);
    --piu-accent: var(--v6-primary);
    --piu-text: var(--v6-text);
    --piu-muted: var(--v6-sub);
    --piu-ok: var(--v6-live);
    --piu-warn: var(--v6-warn);
    --piu-danger: var(--v6-red);
}

#piulink-demo[data-piu-theme="dark"] {
    color-scheme: dark;
    --v6-bg: #0e1420;
    --v6-paper: #181f2e;
    --v6-soft: #222c3e;
    --v6-glass: #181f2ef0;
    --v6-text: #f0f4ff;
    --v6-sub: #b1bdd1;
    --v6-mute: #96a7bf;
    --v6-line: #2c374b;
    --v6-hover: #2a364c;
    --v6-blue: #94b7ff;
    --v6-primary: #3261e7;
    --v6-primary-hover: #244ece;
    --v6-tint: #20365a;
    --v6-live: #63dfb6;
    --v6-mint: #13392f;
    --v6-warn: #ffc97e;
    --v6-sand: #46331f;
    --v6-red: #ff949a;
    --v6-rose: #47212c;
    --v6-shadow: none;
    --v6-veil: #05091388;
    --v6-knob: #46546b;

    --bg: var(--v6-bg);
    --surface: var(--v6-paper);
    --ink: var(--v6-text);
    --muted: var(--v6-sub);
    --line: var(--v6-line);
    --accent: var(--v6-primary);
    --piu-bg: var(--v6-bg);
    --piu-surface: var(--v6-paper);
    --piu-glass: var(--v6-paper);
    --piu-glass-soft: var(--v6-soft);
    --piu-glass-edge: var(--v6-line);
    --piu-input-bg: var(--v6-paper);
    --piu-accent: var(--v6-primary);
    --piu-text: var(--v6-text);
    --piu-muted: var(--v6-sub);
    --piu-ok: var(--v6-live);
    --piu-warn: var(--v6-warn);
    --piu-danger: var(--v6-red);
}

/* Base Canvas & Clean Typography */
#piulink-demo {
    font-family: var(--v6-font);
    font-size: 14px;
    line-height: 1.5;
    color: var(--v6-text);
    background: var(--v6-bg);
    font-variant-numeric: tabular-nums;
    -webkit-font-smoothing: antialiased;
}

#piulink-demo .p-wallpaper,
#piulink-demo .p-wallpaper-fold {
    display: none !important;
}

#piulink-demo #p-stage,
#piulink-demo #p-window {
    background: var(--v6-bg) !important;
    color: var(--v6-text);
    border: none !important;
    box-shadow: none !important;
    backdrop-filter: none !important;
}

#piulink-demo #p-window {
    display: flex;
    flex-direction: column;
    height: 100vh;
    width: 100%;
    overflow: hidden;
}

#piulink-demo #p-home {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow-y: auto;
    overflow-x: hidden;
    padding: 0 !important;
    background: var(--v6-bg);
}

#piulink-demo #p-home::-webkit-scrollbar {
    width: 6px;
}
#piulink-demo #p-home::-webkit-scrollbar-thumb {
    background: var(--v6-line);
    border-radius: 6px;
}

#piulink-demo #p-home-content {
    flex: 1 0 auto;
    width: 100%;
    padding: 0;
    margin: 0;
}

/* ==========================================================================
   Unified V6.6 Top Bar (我的设备 | 文件传输 | 设置 + 设备自查 + Window Controls)
   ========================================================================== */
#piulink-demo #p-titlebar.v6-top {
    flex: none;
    height: 64px;
    min-height: 64px;
    padding: 0 !important;
    background: var(--v6-paper) !important;
    border-bottom: 1px solid var(--v6-line) !important;
    backdrop-filter: none !important;
    display: flex;
    align-items: stretch;
    position: relative;
    z-index: 20;
}

.v6-topinner,
.v6-container,
.v6-setbody {
    margin: 0 auto;
    width: min(1136px, 90%);
}

.v6-topinner {
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    position: relative;
    gap: 16px;
}

#piulink-demo .v6-brand-btn {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    font-size: 20px !important;
    font-weight: 720 !important;
    letter-spacing: -0.7px;
    line-height: 1;
    color: var(--v6-text) !important;
    background: transparent !important;
    border: 0 !important;
    padding: 6px 4px;
    border-radius: 10px;
    cursor: pointer;
    transition: opacity .16s var(--v6-ease);
}
#piulink-demo .v6-brand-btn:hover {
    opacity: .84;
}
.v6-brand-mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 8px;
    background: var(--v6-tint);
    color: var(--v6-blue);
}

.v6-mainnav {
    display: flex;
    align-items: center;
    gap: 4px;
    position: absolute;
    left: 50%;
    top: 0;
    height: 100%;
    transform: translateX(-50%);
}

.v6-mainnav .v6-navbtn {
    height: 100%;
    padding: 0 20px;
    font-size: 14px;
    font-weight: 560;
    color: var(--v6-sub);
    background: transparent;
    border: 0;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    position: relative;
    cursor: pointer;
    white-space: nowrap;
    transition: color .16s var(--v6-ease);
}
.v6-mainnav .v6-navbtn:focus:not(:focus-visible) {
    outline: none !important;
    box-shadow: none !important;
}
.v6-mainnav .v6-navbtn:hover {
    color: var(--v6-blue);
    background: transparent;
}
.v6-mainnav .v6-navbtn.is-on {
    color: var(--v6-blue);
    font-weight: 630;
}
.v6-mainnav .v6-navbtn.is-on::after {
    content: "";
    position: absolute;
    bottom: -1px;
    left: 15px;
    right: 15px;
    height: 3px;
    border-radius: 2px 2px 0 0;
    background: var(--v6-blue);
}

.v6-topacts {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-left: auto;
}

.v6-check-btn {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 34px;
    padding: 0 11px;
    border-radius: 9px;
    font-size: 13px;
    font-weight: 530;
    color: var(--v6-sub);
    background: transparent;
    border: 1px solid transparent;
    cursor: pointer;
    transition: background-color .16s, color .16s, border-color .16s;
}
.v6-check-btn:hover {
    background: var(--v6-hover);
    color: var(--v6-blue);
}
.v6-check-btn .v6-check-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #16bb87;
    flex: none;
}
.v6-check-btn.needs-review .v6-check-dot {
    background: #eba440;
}
.v6-check-btn.needs-review {
    color: var(--v6-warn);
}
.v6-check-btn.is-muted .v6-check-dot {
    background: #94a3b8;
}

#piulink-demo .v6-win-controls {
    display: flex;
    align-items: center;
    gap: 2px;
    position: absolute;
    right: 12px;
    top: 50%;
    transform: translateY(-50%);
    z-index: 25;
}
@media (max-width: 1440px) {
    #piulink-demo .v6-topacts {
        padding-right: 116px;
    }
}
@media (max-width: 1080px) {
    #piulink-demo .v6-topinner {
        width: 100%;
        padding: 0 112px 0 14px;
        gap: 8px;
        box-sizing: border-box;
    }
    #piulink-demo .v6-mainnav {
        position: static;
        transform: none;
        flex: 0 1 auto;
        min-width: 0;
        gap: 2px;
    }
    #piulink-demo .v6-mainnav .v6-navbtn {
        padding: 0 11px;
        font-size: 13px;
        gap: 5px;
    }
    #piulink-demo .v6-mainnav .v6-navbtn.is-on::after {
        left: 8px;
        right: 8px;
    }
    #piulink-demo .v6-brand-btn {
        font-size: 17px !important;
        gap: 6px;
        white-space: nowrap;
        flex: none;
    }
    #piulink-demo .v6-brand-mark {
        width: 24px;
        height: 24px;
    }
    #piulink-demo .v6-topacts {
        padding-right: 0;
        gap: 6px;
        flex: none;
    }
    #piulink-demo .v6-check-btn {
        padding: 0 8px;
        font-size: 12px;
        gap: 5px;
        white-space: nowrap;
    }
    #piulink-demo .v6-ai-btn {
        padding: 0 8px;
        font-size: 11.5px;
        white-space: nowrap;
    }
}
@media (max-width: 760px) {
    #piulink-demo .v6-mainnav .v6-navbtn svg {
        display: none;
    }
    #piulink-demo .v6-mainnav .v6-navbtn {
        padding: 0 8px;
        font-size: 12.5px;
    }
    #piulink-demo .v6-brand-btn span:last-child {
        display: none;
    }
}
#piulink-demo .v6-win-controls .p-icon-button {
    width: 32px;
    height: 32px;
    border-radius: 8px;
    background: transparent !important;
    border: none !important;
    color: var(--v6-sub) !important;
    box-shadow: none !important;
}
#piulink-demo .v6-win-controls .p-icon-button:hover {
    background: var(--v6-hover) !important;
    color: var(--v6-text) !important;
}
#piulink-demo .v6-win-controls .p-icon-button.is-close:hover {
    background: var(--v6-rose) !important;
    color: var(--v6-red) !important;
}

/* ==========================================================================
   V6.6 Shared Surface, Buttons, Switches, Inputs, Badges
   ========================================================================== */
.v6-surface {
    border: 1px solid var(--v6-line);
    background: var(--v6-paper);
    border-radius: 18px;
    box-shadow: var(--v6-shadow);
    min-width: 0;
}

#piulink-demo .p-btn {
    height: 38px;
    border-radius: 10px;
    padding: 0 16px;
    font-size: 13.5px;
    font-weight: 560;
    border: 1px solid var(--v6-line);
    background: var(--v6-paper);
    color: var(--v6-text);
    box-shadow: none;
    transition: background-color .16s, border-color .16s, color .16s, box-shadow .16s, transform .16s;
}
#piulink-demo .p-btn:hover:not(:disabled) {
    background: var(--v6-hover);
    color: var(--v6-text);
    transform: none;
}
#piulink-demo .p-btn:active:not(:disabled) {
    transform: scale(.975);
}
#piulink-demo .p-btn.p-primary {
    background: var(--v6-primary) !important;
    color: #ffffff !important;
    border: 1px solid rgba(34, 75, 197, .14) !important;
    box-shadow: 0 2px 4px rgba(27, 69, 181, .12) !important;
}
#piulink-demo .p-btn.p-primary:hover:not(:disabled) {
    background: var(--v6-primary-hover) !important;
    color: #ffffff !important;
}
#piulink-demo .p-btn.p-secondary {
    background: var(--v6-soft) !important;
    color: var(--v6-text) !important;
    border-color: transparent !important;
}
#piulink-demo .p-btn.p-secondary:hover:not(:disabled) {
    background: var(--v6-hover) !important;
}
#piulink-demo .p-btn.p-ghost {
    background: transparent !important;
    color: var(--v6-sub) !important;
    border-color: transparent !important;
}
#piulink-demo .p-btn.p-ghost:hover:not(:disabled) {
    background: var(--v6-hover) !important;
    color: var(--v6-text) !important;
}
#piulink-demo .p-btn.p-tint {
    background: var(--v6-tint) !important;
    color: var(--v6-blue) !important;
    border-color: transparent !important;
}
#piulink-demo .p-btn.p-danger {
    background: var(--v6-rose) !important;
    color: var(--v6-red) !important;
    border-color: transparent !important;
}
#piulink-demo .p-btn.v6-sm {
    height: 34px;
    font-size: 13px;
    border-radius: 8px;
    padding: 0 13px;
}

/* V6.6 Refined Switch (40x23px pill, #c6cfde/#46546b off, #396af1 on) */
#piulink-demo input.p-switch[type="checkbox"] {
    appearance: none;
    -webkit-appearance: none;
    width: 40px !important;
    height: 23px !important;
    min-width: 40px;
    border-radius: 50px !important;
    background: var(--v6-knob) !important;
    border: none !important;
    position: relative;
    cursor: pointer;
    flex: none;
    transition: background-color .2s var(--v6-ease);
    box-shadow: none !important;
}
#piulink-demo input.p-switch[type="checkbox"]::after {
    content: "";
    position: absolute;
    top: 3px;
    left: 3px;
    width: 17px;
    height: 17px;
    border-radius: 50%;
    background: #ffffff;
    box-shadow: 0 1px 3px rgba(24, 39, 76, .24);
    transition: transform .2s var(--v6-ease);
    transform: translateX(0);
}
#piulink-demo input.p-switch[type="checkbox"]:checked {
    background: #396af1 !important;
}
#piulink-demo input.p-switch[type="checkbox"]:checked::after {
    transform: translateX(17px);
}
#piulink-demo input.p-switch[type="checkbox"]:disabled {
    opacity: .45;
    cursor: default;
}

/* V6.6 Inputs & Selects */
#piulink-demo .p-field,
#piulink-demo .p-bento-select {
    border: 1px solid var(--v6-line) !important;
    border-radius: 9px !important;
    background: var(--v6-paper) !important;
    color: var(--v6-text) !important;
    font-size: 13.5px;
    padding: 7px 12px;
    min-height: 36px;
    box-shadow: none !important;
}
#piulink-demo select.p-field,
#piulink-demo select.p-bento-select {
    background-color: var(--v6-soft) !important;
    border-color: transparent !important;
    padding: 7px 28px 7px 12px;
    font-size: 13px;
    cursor: pointer;
}
#piulink-demo .p-field:focus,
#piulink-demo .p-bento-select:focus {
    border-color: var(--v6-blue) !important;
    outline: none;
    box-shadow: 0 0 0 3px var(--v6-tint) !important;
}
#piulink-demo input.p-range[type="range"] {
    accent-color: #3869ef;
    cursor: pointer;
}

/* V6.6 Badges & Banners */
#piulink-demo .p-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    background: var(--v6-mint) !important;
    color: var(--v6-live) !important;
    border: none !important;
    padding: 4px 10px;
    border-radius: 7px;
    font-size: 12px;
    font-weight: 560;
}
#piulink-demo .p-badge.p-badge-warn {
    background: var(--v6-sand) !important;
    color: var(--v6-warn) !important;
}
#piulink-demo .p-banner {
    background: var(--v6-tint) !important;
    border: 1px solid var(--v6-line) !important;
    color: var(--v6-text) !important;
    border-radius: 13px;
    padding: 12px 16px;
}
#piulink-demo .p-banner.is-success {
    background: var(--v6-mint) !important;
    color: var(--v6-live) !important;
    border-color: transparent !important;
}
#piulink-demo .p-banner.p-error {
    background: var(--v6-rose) !important;
    color: var(--v6-red) !important;
    border-color: transparent !important;
}

/* V6.6 Diagnostics Self-check Grid & Hover Tooltips */
#piulink-demo .p-diag-grid {
    margin-top: 12px;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(205px, 1fr));
    gap: 10px;
}
#piulink-demo .p-diag-item {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    padding: 10px 12px;
    border: 1px solid var(--v6-line);
    border-radius: 10px;
    background: var(--v6-soft);
}
#piulink-demo .p-diag-label {
    position: relative;
    display: inline-flex;
    align-items: center;
    width: fit-content;
    max-width: 100%;
    color: var(--v6-sub);
    font-size: 12px;
    font-weight: 500;
    line-height: 1.4;
}
#piulink-demo .p-diag-label.is-tip {
    cursor: help;
    text-decoration: underline dotted;
    text-underline-offset: 3px;
    outline: none;
}
#piulink-demo .p-diag-label.is-tip:hover::after,
#piulink-demo .p-diag-label.is-tip:focus-visible::after {
    opacity: 1;
    visibility: visible;
    transform: translateY(0);
}
#piulink-demo .p-diag-label.is-tip::after {
    content: attr(data-tooltip);
    position: absolute;
    left: 0;
    top: calc(100% + 7px);
    z-index: 50;
    width: max-content;
    max-width: min(300px, 70vw);
    padding: 7px 10px;
    border: 1px solid rgba(255, 255, 255, .14);
    border-radius: 8px;
    background: #1b263b;
    color: #f5f8ff;
    box-shadow: 0 8px 24px rgba(14, 22, 38, .22);
    font-size: 12px;
    font-weight: 450;
    line-height: 1.5;
    text-align: left;
    text-decoration: none;
    white-space: normal;
    pointer-events: none;
    opacity: 0;
    visibility: hidden;
    transform: translateY(-3px);
    transition: opacity .14s ease, transform .14s ease, visibility .14s ease;
}
#piulink-demo .p-diag-label.is-tip:focus-visible {
    border-radius: 3px;
    box-shadow: 0 0 0 2px var(--v6-tint);
}
#piulink-demo .p-diag-value {
    color: var(--v6-text);
    font-size: 13.5px;
    font-weight: 600;
    line-height: 1.45;
    overflow-wrap: anywhere;
}
#piulink-demo .p-diag-value.is-ok {
    color: var(--v6-live);
}
#piulink-demo .p-diag-value.is-warn {
    color: var(--v6-warn);
}

/* ==========================================================================
   V6.6 Home View (我的设备)
   ========================================================================== */
#piulink-demo .p-home-shell {
    width: min(1136px, 90%) !important;
    max-width: none !important;
    margin: 0 auto !important;
    padding: 0 0 28px 0 !important;
}

.v6-title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin: clamp(22px, 3.6vh, 38px) 0 20px;
}
.v6-title-row h1 {
    margin: 0;
    font-size: 27px;
    font-weight: 660;
    letter-spacing: -0.55px;
    line-height: 1.32;
    color: var(--v6-text);
}
.v6-title-actions {
    display: flex;
    align-items: center;
    gap: 10px;
}

#piulink-demo .p-home-top {
    display: grid !important;
    grid-template-columns: minmax(0, 1.97fr) minmax(312px, 1fr) !important;
    gap: 24px !important;
    align-items: start !important;
}
#piulink-demo .p-home-shell.is-few-devices .p-home-top {
    align-items: stretch !important;
}

.v6-leftpane {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0;
}

/* V6.6 Hero Feature Card (1:1 alpine twilight/sunrise gradient backdrop) */
#piulink-demo .p-hero-card {
    border-radius: 20px !important;
    background: linear-gradient(120deg, #102a5c 0%, #1d4696 52%, #295fd1 100%) !important;
    border: none !important;
    color: #ffffff !important;
    padding: 18px 24px 20px !important;
    min-height: 184px;
    box-shadow: 0 8px 24px rgba(18, 54, 121, .16) !important;
    position: relative;
    overflow: visible;
    display: flex;
    flex-direction: column;
}
.v6-hero-bg {
    position: absolute;
    inset: 0;
    z-index: 0;
    pointer-events: none;
    overflow: hidden;
    border-radius: inherit;
}
.v6-hero-bg svg {
    width: 100%;
    height: 100%;
    display: block;
}
#piulink-demo .p-hero-card .p-hero {
    position: relative;
    z-index: 1;
    display: flex !important;
    flex-direction: column !important;
    justify-content: space-between !important;
    align-items: stretch !important;
    gap: 10px !important;
    flex: 1;
    padding: 0 !important;
    margin: 0 !important;
}
.v6-hero-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
}
#piulink-demo .p-hero-card .p-eyebrow {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: rgba(240, 246, 255, .90) !important;
    font-size: 13px;
    font-weight: 540;
    margin: 0 !important;
}
#piulink-demo .p-hero-card .p-hero-text {
    display: flex;
    flex-direction: column;
    gap: 0;
    max-width: 100%;
}
#piulink-demo .p-hero-card h1 {
    color: #ffffff !important;
    font-size: clamp(28px, 2.8vw, 38px) !important;
    font-weight: 660 !important;
    letter-spacing: -0.9px !important;
    line-height: 1.15 !important;
    margin: 6px 0 10px !important;
    text-shadow: 0 2px 12px rgba(8, 22, 54, .24);
}
#piulink-demo .p-hero-card .p-hero-status,
#piulink-demo .p-hero-card .p-connect-status {
    color: rgba(244, 248, 255, .92) !important;
    font-size: 13.5px;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    margin: 0 !important;
}
#piulink-demo .p-hero-card .p-hero-more {
    position: static !important;
    background: rgba(17, 33, 83, .30) !important;
    color: #ffffff !important;
    border: none !important;
    border-radius: 50% !important;
    width: 34px !important;
    height: 34px !important;
    padding: 0 !important;
    flex: none;
    backdrop-filter: blur(6px);
}
#piulink-demo .p-hero-card .p-hero-more:hover {
    background: rgba(20, 41, 86, .58) !important;
}
#piulink-demo .p-hero-card .p-connect-row {
    margin-top: 22px !important;
    display: flex;
    align-items: center;
    gap: 10px;
}
#piulink-demo .p-hero-card #p-connect-main.p-primary {
    background: #ffffff !important;
    color: #17305a !important;
    border: 0 !important;
    border-radius: 11px !important;
    height: 41px !important;
    padding: 0 20px !important;
    font-size: 14px !important;
    font-weight: 640 !important;
    gap: 8px !important;
    box-shadow: 0 3px 12px rgba(3, 28, 73, .20) !important;
}
#piulink-demo .p-hero-card #p-connect-main.p-primary:hover:not(:disabled) {
    background: #edf3ff !important;
    color: #1240a2 !important;
}
#piulink-demo .p-hero-card .p-cancel {
    background: rgba(255, 255, 255, .18) !important;
    color: #ffffff !important;
    border: 1px solid rgba(255, 255, 255, .28) !important;
    height: 41px !important;
}
.v6-hero-chip {
    font-size: 11.5px;
    font-weight: 520;
    color: rgba(235, 244, 255, .90);
    background: rgba(255, 255, 255, .14);
    border: 1px solid rgba(255, 255, 255, .22);
    border-radius: 999px;
    padding: 3px 10px;
    backdrop-filter: blur(6px);
}
.v6-hero-code-form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-top: 6px;
}
.v6-hero-input-row,
.v6-hero-pwd-row {
    display: flex;
    align-items: center;
    gap: 10px;
}
.v6-hero-code-wrap {
    position: relative;
    flex: 1;
    width: 100%;
    display: flex;
    align-items: center;
}
.v6-hero-code-input {
    width: 100%;
    height: 46px;
    border-radius: 12px;
    border: 1px solid rgba(255, 255, 255, .28);
    background: rgba(8, 22, 54, .34);
    color: #ffffff;
    padding: 0 56px 0 16px;
    font-size: 18px;
    font-weight: 640;
    font-family: ui-monospace, "Cascadia Mono", "Consolas", monospace;
    letter-spacing: 1.2px;
    outline: none;
    backdrop-filter: blur(8px);
    transition: border-color .15s ease, background .15s ease;
}
.v6-hero-history-btn {
    position: absolute;
    right: 6px;
    height: 34px;
    padding: 0 9px;
    border: 1px solid rgba(255, 255, 255, .18);
    border-radius: 9px;
    background: rgba(255, 255, 255, .10);
    color: rgba(240, 246, 255, .92);
    display: inline-flex;
    align-items: center;
    gap: 3px;
    cursor: pointer;
    transition: background .15s ease, border-color .15s ease;
}
.v6-hero-history-btn:hover,
.v6-hero-history-btn.is-open {
    background: rgba(255, 255, 255, .22);
    border-color: rgba(255, 255, 255, .42);
}
.v6-hero-history-dropdown {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    right: 0;
    z-index: 40;
    border-radius: 14px;
    background: rgba(14, 24, 48, .96);
    border: 1px solid rgba(255, 255, 255, .20);
    box-shadow: 0 14px 36px rgba(6, 12, 28, .48);
    backdrop-filter: blur(18px);
    padding: 6px;
    max-height: 290px;
    overflow-y: auto;
}
.v6-hero-history-empty {
    padding: 16px 12px;
    text-align: center;
    font-size: 12.5px;
    color: rgba(215, 228, 252, .72);
}
.v6-hero-history-row {
    display: flex;
    align-items: center;
    gap: 4px;
    border-radius: 10px;
    padding: 2px;
}
.v6-hero-history-row:hover {
    background: rgba(255, 255, 255, .09);
}
.v6-hero-history-item {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    color: #ffffff;
    text-align: left;
    padding: 7px 9px;
    border-radius: 8px;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 2px;
}
.v6-hero-history-main {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
}
.v6-hero-history-code {
    font-family: ui-monospace, "Cascadia Mono", "Consolas", monospace;
    font-size: 14px;
    font-weight: 650;
    letter-spacing: 0.6px;
    color: #ffffff;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.v6-hero-history-badge {
    flex-shrink: 0;
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 999px;
    background: rgba(96, 165, 250, .24);
    color: #dbeafe;
    border: 1px solid rgba(147, 197, 253, .30);
}
.v6-hero-history-sub {
    font-size: 11.5px;
    color: rgba(215, 228, 252, .72);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.v6-hero-history-act {
    width: 28px;
    height: 28px;
    flex-shrink: 0;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: rgba(226, 238, 255, .82);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
}
.v6-hero-history-act:hover {
    background: rgba(255, 255, 255, .16);
    color: #ffffff;
}
.v6-hero-history-act.is-del:hover {
    background: rgba(239, 68, 68, .28);
    color: #fecaca;
}
.v6-hero-history-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-top: 4px;
    padding: 6px 8px 2px;
    border-top: 1px solid rgba(255, 255, 255, .12);
}
.v6-hero-history-foot-btn {
    border: 0;
    background: transparent;
    color: rgba(219, 234, 254, .90);
    font-size: 12px;
    cursor: pointer;
    padding: 3px 6px;
    border-radius: 6px;
}
.v6-hero-history-foot-btn:hover {
    background: rgba(255, 255, 255, .12);
}
.v6-hero-history-foot-btn.is-danger {
    color: #fca5a5;
}
.v6-hero-code-input::placeholder {
    color: rgba(226, 238, 255, .64);
    font-family: inherit;
    font-size: 13.5px;
    font-weight: 450;
    letter-spacing: 0;
}
.v6-hero-code-input:focus {
    border-color: rgba(255, 255, 255, .72);
    background: rgba(8, 22, 54, .48);
}
.v6-hero-pwd-wrap {
    position: relative;
    flex: 1;
    display: flex;
    align-items: center;
}
.v6-hero-pwd-input {
    width: 100%;
    height: 41px;
    border-radius: 11px;
    border: 1px solid rgba(255, 255, 255, .24);
    background: rgba(8, 22, 54, .28);
    color: #ffffff;
    padding: 0 54px 0 14px;
    font-size: 13.5px;
    outline: none;
    backdrop-filter: blur(8px);
}
.v6-hero-pwd-input::placeholder {
    color: rgba(226, 238, 255, .60);
}
.v6-hero-pwd-input:focus {
    border-color: rgba(255, 255, 255, .65);
    background: rgba(8, 22, 54, .44);
}
.v6-hero-eye-btn {
    position: absolute;
    right: 6px;
    height: 28px;
    padding: 0 8px;
    font-size: 11.5px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: rgba(235, 244, 255, .86);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
}
.v6-hero-eye-btn:hover {
    background: rgba(255, 255, 255, .14);
    color: #ffffff;
}
.v6-host-temp-input {
    flex: 1;
    min-width: 0;
    height: 28px;
    border-radius: 7px;
    border: 1px solid var(--v6-line);
    background: var(--v6-paper);
    color: var(--v6-ink);
    padding: 0 8px;
    font-size: 12.5px;
    font-family: ui-monospace, "Cascadia Mono", "Consolas", monospace;
}
.v6-host-mini-save {
    height: 26px !important;
    padding: 0 10px !important;
    font-size: 11.5px !important;
    border-radius: 7px !important;
}
.v6-host-fixed-status {
    font-size: 12.5px !important;
    font-weight: 540 !important;
    opacity: .85;
}

/* Empty State Card */
#piulink-demo .p-empty {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 18px !important;
    box-shadow: var(--v6-shadow) !important;
    padding: 36px 24px !important;
}

/* Other Devices Section (V6.6 clean white surface + hairline list) */
#piulink-demo .p-devices-section {
    margin-top: 24px;
}
#piulink-demo .p-section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 16px !important;
    font-weight: 650 !important;
    color: var(--v6-text) !important;
    letter-spacing: -0.2px;
    margin: 0 2px 12px !important;
}
.v6-count {
    font-size: 13.5px;
    margin-left: 6px;
    font-weight: 540;
    color: var(--v6-mute);
}
#piulink-demo .p-device-grid {
    display: grid !important;
    grid-template-columns: repeat(2, minmax(0, 1fr)) !important;
    gap: 8px !important;
    background: transparent !important;
    border: none !important;
    border-radius: 0 !important;
    box-shadow: none !important;
    padding: 0 2px 2px 0 !important;
    max-height: 232px;
    overflow-y: auto;
    align-content: start;
}
#piulink-demo .p-device-card {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 13px !important;
    box-shadow: var(--v6-shadow) !important;
    padding: 5px 8px 5px 10px !important;
    display: flex !important;
    align-items: center !important;
    justify-content: space-between !important;
    gap: 8px !important;
    min-height: 52px;
    transition: border-color .16s ease, box-shadow .16s ease, background-color .16s ease;
}
#piulink-demo .p-device-card:hover {
    border-color: rgba(49, 95, 223, .32) !important;
}
#piulink-demo .p-device-card + .p-device-card {
    border-top: 1px solid var(--v6-line) !important;
}
#piulink-demo .p-device-main {
    min-height: 40px;
    padding: 3px 4px 3px 0 !important;
    background: transparent !important;
    border: none !important;
    border-radius: 8px;
    flex: 1;
    min-width: 0;
    display: grid !important;
    grid-template-columns: 30px minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px;
    text-align: left;
    color: var(--v6-text) !important;
    cursor: pointer;
}
#piulink-demo .p-device-main:hover {
    background: transparent !important;
}
.v6-dev-thumb {
    width: 30px;
    height: 24px;
    border-radius: 7px;
    background: linear-gradient(135deg, #3261e7 0%, #6898ff 100%);
    color: #ffffff;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    box-shadow: 0 2px 5px rgba(49, 95, 223, .20);
    flex: none;
}
.v6-dev-thumb-sm {
    width: 28px;
    height: 22px;
    border-radius: 6px;
}
.v6-dev-info {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
}
#piulink-demo .p-device-name {
    font-size: 13px;
    font-weight: 620;
    color: var(--v6-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.v6-dev-sub {
    font-size: 11px;
    color: var(--v6-mute);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.v6-dev-status {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 1px;
    flex: none;
    white-space: nowrap;
    padding-right: 2px;
}
.v6-dev-status-top {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    font-weight: 550;
    line-height: 1.2;
    white-space: nowrap;
    color: var(--v6-sub);
}
.v6-dev-status-sub {
    font-size: 10.5px;
    line-height: 1.2;
    white-space: nowrap;
    color: var(--v6-mute);
}
.v6-dev-actions {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    flex: none;
}
#piulink-demo .v6-dev-connect {
    min-width: 48px;
    height: 28px !important;
    padding: 0 10px !important;
    border-radius: 7px !important;
    font-size: 12px !important;
    font-weight: 600 !important;
}
#piulink-demo .v6-dev-more {
    width: 26px !important;
    height: 26px !important;
    border-radius: 7px !important;
    background: transparent !important;
    border: none !important;
    color: var(--v6-mute) !important;
    box-shadow: none !important;
}
#piulink-demo .v6-dev-more:hover {
    background: var(--v6-hover) !important;
    color: var(--v6-text) !important;
}

/* Right Local Host Card (.p-host-home-card -> V6.6 .local) */
#piulink-demo .p-host-home-card {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 18px !important;
    box-shadow: var(--v6-shadow) !important;
    padding: 22px 24px 0 !important;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    min-height: 416px;
}
#piulink-demo .p-host-home-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin-bottom: 8px;
}
#piulink-demo .p-host-home-head h2 {
    margin: 0;
    font-size: 16.5px;
    font-weight: 650;
    color: var(--v6-text);
}
.v6-host-center {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    padding: 18px 8px 20px;
    gap: 8px;
}
.v6-host-art {
    width: 172px;
    max-width: 100%;
    margin-bottom: 6px;
}
.v6-host-art svg {
    width: 100%;
    height: auto;
    display: block;
}
.v6-host-name {
    font-size: 16px;
    font-weight: 650;
    color: var(--v6-text);
    letter-spacing: -0.2px;
}
.v6-host-status {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    font-size: 12.5px;
    color: var(--v6-sub);
}
.v6-host-code-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    margin-bottom: 12px;
    border-radius: 12px;
    background: var(--v6-soft);
    border: 1px solid var(--v6-line);
}
.v6-host-code-row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 26px;
}
.v6-host-code-label {
    font-size: 12px;
    color: var(--v6-sub);
    white-space: nowrap;
    flex: none;
}
.v6-host-code-val {
    flex: 1;
    min-width: 0;
    font-family: "Cascadia Mono", "Consolas", ui-monospace, SFMono-Regular, monospace;
    font-size: 14px;
    font-weight: 660;
    letter-spacing: 0.4px;
    color: var(--v6-text);
    text-align: right;
    font-variant-numeric: tabular-nums;
    user-select: text;
}
.v6-host-code-btns {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    flex: none;
}
#piulink-demo .v6-host-mini-btn {
    width: 26px !important;
    height: 26px !important;
    border-radius: 7px !important;
    padding: 0 !important;
    background: transparent !important;
    border: none !important;
    color: var(--v6-sub) !important;
    box-shadow: none !important;
}
#piulink-demo .v6-host-mini-btn:hover:not(:disabled) {
    background: var(--v6-hover) !important;
    color: var(--v6-blue) !important;
}
.v6-host-rotation-select {
    margin-left: auto;
    height: 26px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid var(--v6-line);
    background: var(--v6-card);
    color: var(--v6-text);
    font-size: 12px;
    font-weight: 550;
    cursor: pointer;
    outline: none;
}
.v6-host-rotation-select:focus {
    border-color: var(--v6-blue);
}
.v6-host-rotation-input {
    max-width: 72px;
    margin-left: auto;
    text-align: right;
}
.v6-host-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    padding-bottom: 14px;
}
#piulink-demo .v6-host-copy-btn {
    flex: 1;
    height: 38px !important;
    border-radius: 10px !important;
    font-weight: 600 !important;
    justify-content: center;
}
#piulink-demo .v6-host-icon-btn {
    width: 38px !important;
    height: 38px !important;
    padding: 0 !important;
    border-radius: 10px !important;
    flex: none;
    justify-content: center;
}
#piulink-demo .p-qr-inline-frame {
    background: #ffffff;
    border: 1px solid var(--v6-line);
    border-radius: 14px;
    padding: 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    margin-bottom: 4px;
    cursor: pointer;
    transition: transform .16s ease, box-shadow .16s ease;
}
#piulink-demo .p-qr-inline-frame:hover {
    transform: translateY(-1px) scale(1.02);
    box-shadow: 0 10px 22px rgba(24, 46, 56, 0.14);
}
#piulink-demo .p-host-footer-rows {
    margin-top: 4px;
    border-top: 1px solid var(--v6-line);
    padding: 6px 0 10px;
}
#piulink-demo .p-host-row-btn {
    background: transparent !important;
    border: none !important;
    padding: 11px 6px !important;
    color: var(--v6-text) !important;
    font-size: 13.5px;
    font-weight: 560;
    border-radius: 10px;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 9px;
    cursor: pointer;
}
#piulink-demo .p-host-row-btn:hover {
    background: var(--v6-hover) !important;
    color: var(--v6-blue) !important;
}
.v6-host-foot-label {
    flex: 1;
    text-align: left;
}
.v6-host-foot-meta {
    font-size: 12.5px;
    font-weight: 520;
    color: var(--v6-mute);
}

/* ==========================================================================
   V6.6 Settings: 3-Scope Role Switcher + Sub-tabs + Annotated Section Grid
   ========================================================================== */
#piulink-demo .p-cockpit-shell {
    width: min(1136px, 90%) !important;
    max-width: none !important;
    margin: 0 auto !important;
    padding: 26px 0 54px !important;
    display: flex;
    flex-direction: column;
    gap: 0 !important;
}

.v6-set-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-bottom: 18px;
    margin-bottom: 26px;
    border-bottom: 1px solid var(--v6-line);
    gap: 14px;
    flex-wrap: wrap;
    min-height: 54px;
}

.v6-set-nav {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
    min-width: 0;
}

.v6-roleseg {
    display: inline-flex;
    align-items: center;
    padding: 4px;
    border-radius: 12px;
    background: var(--v6-soft);
    border: 1px solid var(--v6-line);
    gap: 2px;
}
.v6-roleseg button {
    padding: 7px 15px;
    border-radius: 9px;
    font-size: 13.5px;
    font-weight: 560;
    color: var(--v6-sub);
    background: transparent;
    border: 0;
    white-space: nowrap;
    cursor: pointer;
    transition: background .15s, color .15s, box-shadow .15s;
}
.v6-roleseg button:hover {
    color: var(--v6-text);
}
.v6-roleseg button.is-on {
    background: var(--v6-paper);
    color: var(--v6-blue);
    font-weight: 640;
    box-shadow: 0 1px 3px rgba(15, 23, 42, .08);
}

.v6-rule {
    width: 1px;
    height: 18px;
    background: var(--v6-line);
    flex: none;
}

.v6-subtabs {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
}
.v6-subtabs button {
    padding: 7px 13px;
    border-radius: 9px;
    font-size: 13.5px;
    font-weight: 540;
    color: var(--v6-sub);
    background: transparent;
    border: 0;
    white-space: nowrap;
    cursor: pointer;
    transition: background .15s, color .15s;
}
.v6-subtabs button:hover {
    background: var(--v6-hover);
    color: var(--v6-text);
}
.v6-subtabs button.is-on {
    background: var(--v6-tint);
    color: var(--v6-blue);
    font-weight: 630;
}

.v6-quiet-state {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--v6-sub);
}

/* Aligned Horizontal Annotated Section Grid (.sec-row) */
.sec-list {
    display: flex;
    flex-direction: column;
    gap: 26px;
}

.sec-row {
    display: grid;
    grid-template-columns: 248px minmax(0, 1fr);
    gap: 32px;
    align-items: start;
}

.sec-row + .sec-row {
    padding-top: 26px;
    border-top: 1px solid var(--v6-line);
}

.sec-meta {
    padding-top: 4px;
}
.sec-meta h2 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 640;
    color: var(--v6-text);
    letter-spacing: -0.2px;
    line-height: 1.4;
}
.sec-meta p {
    margin: 6px 0 0;
    font-size: 12.5px;
    color: var(--v6-sub);
    line-height: 1.62;
}

.sec-card {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 12px;
}

.v6-card-rows {
    border: 1px solid var(--v6-line);
    background: var(--v6-paper);
    border-radius: 15px;
    box-shadow: var(--v6-shadow);
    padding: 0 22px;
    min-width: 0;
}

.v6-card-pad {
    border: 1px solid var(--v6-line);
    background: var(--v6-paper);
    border-radius: 15px;
    box-shadow: var(--v6-shadow);
    padding: 18px 22px;
    min-width: 0;
}

/* Clean V6.6 Setting Rows inside .v6-card-rows */
.v6-card-rows .p-setting-row {
    display: flex !important;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 60px;
    padding: 13px 0 !important;
    margin: 0 !important;
    border: none !important;
    border-radius: 0 !important;
    background: transparent !important;
}
.v6-card-rows .p-setting-row + .p-setting-row,
.v6-card-rows .p-setting-row + .v6-field-block,
.v6-card-rows .v6-field-block + .p-setting-row,
.v6-card-rows .v6-field-block + .v6-field-block,
.v6-card-rows .v6-row-div {
    border-top: 1px solid var(--v6-line) !important;
}
.v6-card-rows .p-setting-row > span:first-child {
    font-size: 14px;
    font-weight: 540;
    color: var(--v6-text);
    flex: 1;
    min-width: 0;
}
.v6-card-rows .p-setting-row > .p-badge {
    flex: none !important;
    width: auto !important;
}
.v6-card-rows .p-setting-row > span:first-child small {
    display: block;
    font-size: 12.5px;
    font-weight: 400;
    color: var(--v6-sub);
    margin-top: 3px;
    line-height: 1.55;
}
.v6-field-block {
    padding: 14px 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
}
.v6-field-block .p-form-field {
    font-size: 13.5px;
    font-weight: 540;
    color: var(--v6-text);
    margin: 0;
}

/* Host Status Bar inside Settings -> 本机被控 (V6.6 surface style) */
#piulink-demo .p-host-status-bar {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 15px !important;
    box-shadow: var(--v6-shadow) !important;
    padding: 14px 20px !important;
    margin-bottom: 22px !important;
    backdrop-filter: none !important;
}
#piulink-demo .p-host-machine-name {
    color: var(--v6-text) !important;
    font-weight: 640;
}
#piulink-demo .p-status-pill-ok {
    background: var(--v6-mint) !important;
    color: var(--v6-live) !important;
    border: none !important;
}
#piulink-demo .p-status-pill-ok.is-offline {
    background: var(--v6-sand) !important;
    color: var(--v6-warn) !important;
}
#piulink-demo .p-host-pill-primary {
    background: var(--v6-tint) !important;
    color: var(--v6-blue) !important;
    border: none !important;
    border-radius: 8px !important;
    height: 34px;
    font-weight: 580;
}
#piulink-demo .p-host-pill-primary:hover:not(:disabled) {
    background: var(--v6-hover) !important;
}
#piulink-demo .p-host-pill-glass {
    background: var(--v6-soft) !important;
    color: var(--v6-text) !important;
    border: none !important;
    border-radius: 8px !important;
    height: 34px;
}

/* Bento Cards (when rendered in Host Security tab) -> Clean V6.6 Surfaces */
#piulink-demo .p-cockpit-client-card,
#piulink-demo .p-bento-card {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 15px !important;
    box-shadow: var(--v6-shadow) !important;
    backdrop-filter: none !important;
}
#piulink-demo .p-cockpit-client-card {
    background: transparent !important;
    border: none !important;
    box-shadow: none !important;
    padding: 0 !important;
}
#piulink-demo .p-cockpit-client-card .p-modal-body {
    padding: 0 !important;
    margin: 0 !important;
    overflow: visible !important;
    max-height: none !important;
}
#piulink-demo .p-cockpit-client-card .p-modal-foot {
    padding: 20px 0 0 !important;
    margin-top: 26px !important;
    border-top: 1px solid var(--v6-line) !important;
    display: flex;
    justify-content: flex-end;
    gap: 10px;
}
#piulink-demo .v6-card-rows .p-setting-row > select.p-field {
    width: auto !important;
    min-width: 168px;
    max-width: 260px;
    height: 36px;
    flex: none !important;
}
#piulink-demo .v6-field-block input.p-field {
    width: 100% !important;
    box-sizing: border-box;
}
.v6-num-unit {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex: none;
}
#piulink-demo .v6-num-input {
    width: 96px !important;
    min-width: 96px;
    height: 34px;
    min-height: 34px;
    text-align: left;
    padding: 5px 10px !important;
}
.v6-unit-label {
    font-size: 13px;
    color: var(--v6-mute);
    min-width: 20px;
}
#piulink-demo .p-host-bento-grid {
    display: flex !important;
    flex-direction: column !important;
    align-items: stretch !important;
    width: 100% !important;
    max-width: none !important;
    gap: 0 !important;
}
#piulink-demo .p-cockpit-shell .sec-list,
#piulink-demo .p-cockpit-shell .sec-row,
#piulink-demo .p-cockpit-shell .p-bento-grid,
#piulink-demo .p-cockpit-shell .p-host-status-bar {
    width: 100% !important;
    max-width: none !important;
    box-sizing: border-box;
}
#piulink-demo .sec-list > .p-bento-grid {
    margin: 0 !important;
}
#piulink-demo .p-bento-seg {
    border-radius: 10px !important;
    background: var(--v6-soft) !important;
    padding: 3px !important;
    border: none !important;
}
#piulink-demo .p-bento-seg-btn {
    border-radius: 7.5px !important;
    color: var(--v6-sub) !important;
    font-weight: 540;
}
#piulink-demo .p-bento-seg-btn.is-active {
    background: var(--v6-paper) !important;
    color: var(--v6-blue) !important;
    font-weight: 640;
    box-shadow: 0 1px 4px rgba(20, 39, 60, .1) !important;
}
#piulink-demo .p-bento-mini-btn {
    background: var(--v6-soft) !important;
    color: var(--v6-text) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 8px !important;
}
#piulink-demo .p-bento-mini-btn:hover:not(:disabled) {
    background: var(--v6-hover) !important;
}
#piulink-demo .p-bento-mini-btn.is-danger {
    background: var(--v6-rose) !important;
    color: var(--v6-red) !important;
    border-color: transparent !important;
}

/* Log Box (V6.6 .logtext) */
#piulink-demo .p-log-box {
    background: #101b2e !important;
    color: #d2e0ff !important;
    font: 12.5px/1.85 Consolas, "Cascadia Mono", monospace !important;
    padding: 16px 18px !important;
    border-radius: 11px !important;
    border: 1px solid var(--v6-line) !important;
    max-height: 300px;
    overflow: auto;
}

/* ==========================================================================
   V6.6 In-Window File Transfer Page (文件传输 — 1:1 with p29_2k.png)
   ========================================================================== */
.v6-files-page {
    width: min(1136px, 90%);
    margin: 0 auto;
    padding: 0 0 42px;
}
.v6-files-grid {
    display: grid;
    grid-template-columns: minmax(0, 1.85fr) minmax(290px, 1fr);
    gap: 24px;
    align-items: start;
}
.v6-files-main {
    min-width: 0;
    display: flex;
    flex-direction: column;
}
.v6-drop-card {
    padding: 36px 28px 22px;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
}
.v6-drop-icon {
    width: 46px;
    height: 46px;
    border-radius: 13px;
    background: var(--v6-tint);
    color: var(--v6-blue);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    margin-bottom: 14px;
}
.v6-drop-card h2 {
    margin: 0;
    font-size: 16.5px;
    font-weight: 650;
    color: var(--v6-text);
}
.v6-drop-sub {
    margin: 6px 0 20px;
    font-size: 13px;
    color: var(--v6-sub);
}
.v6-drop-controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    flex-wrap: wrap;
}
#piulink-demo .v6-drop-select {
    width: auto !important;
    min-width: 168px;
    max-width: 240px;
    height: 38px;
    flex: none;
}
.v6-recv-strip {
    margin-top: 22px;
    padding-top: 14px;
    border-top: 1px solid var(--v6-line);
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--v6-sub);
}
.v6-recv-text {
    min-width: 0;
}
.v6-history-section {
    margin-top: 24px;
}
.v6-history-list {
    padding: 4px 20px;
}
.v6-history-empty {
    padding: 24px 0;
    text-align: center;
    font-size: 13px;
    color: var(--v6-mute);
}
.v6-history-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    padding: 15px 0;
}
.v6-history-row + .v6-history-row {
    border-top: 1px solid var(--v6-line);
}
.v6-history-info {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 3px;
}
.v6-history-info strong {
    font-size: 14px;
    font-weight: 600;
    color: var(--v6-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.v6-history-info small {
    font-size: 12px;
    color: var(--v6-mute);
}
.v6-history-meta {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex: none;
}
.v6-xfer-pill {
    display: inline-flex;
    align-items: center;
    padding: 4px 10px;
    border-radius: 7px;
    font-size: 12px;
    font-weight: 560;
}
.v6-xfer-pill.is-done {
    background: var(--v6-mint);
    color: var(--v6-live);
}
.v6-xfer-pill.is-sending {
    background: var(--v6-tint);
    color: var(--v6-blue);
}
.v6-xfer-pill.is-failed {
    background: var(--v6-rose);
    color: var(--v6-red);
}
.v6-files-side {
    padding: 20px 20px 18px;
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.v6-files-side h3 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 650;
    color: var(--v6-text);
}
.v6-side-devs {
    display: flex;
    flex-direction: column;
    gap: 4px;
}
.v6-side-dev-row {
    width: 100%;
    border: 0;
    background: transparent;
    border-radius: 10px;
    padding: 9px 10px;
    display: flex;
    align-items: center;
    gap: 12px;
    text-align: left;
    cursor: pointer;
    transition: background-color .15s;
}
.v6-side-dev-row:hover {
    background: var(--v6-hover);
}
.v6-side-dev-row.is-selected {
    background: var(--v6-tint);
}
.v6-side-dev-info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
}
.v6-side-dev-info strong {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--v6-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.v6-side-dev-info small {
    font-size: 12px;
    color: var(--v6-mute);
}
.v6-side-check {
    font-size: 14px;
    font-weight: 700;
    color: var(--v6-blue);
    flex: none;
}
.v6-side-foot-btn {
    margin-top: 4px;
    width: 100%;
    height: 38px;
    border-radius: 10px;
    border: 0;
    background: var(--v6-soft);
    color: var(--v6-text);
    font-size: 13px;
    font-weight: 560;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    cursor: pointer;
    transition: background-color .15s, color .15s;
}
.v6-side-foot-btn:hover {
    background: var(--v6-hover);
    color: var(--v6-blue);
}
@media (max-width: 900px) {
    .v6-files-grid {
        grid-template-columns: minmax(0, 1fr);
    }
}

/* ==========================================================================
   V6.6 Modals, Context Menu, Footer, Toast
   ========================================================================== */
#piulink-demo .p-modal-backdrop {
    background: var(--v6-veil) !important;
    backdrop-filter: blur(5px);
}
#piulink-demo .p-modal {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 21px !important;
    box-shadow: 0 22px 72px rgba(14, 35, 65, .20), 0 2px 9px rgba(14, 35, 65, .07) !important;
    color: var(--v6-text) !important;
}
#piulink-demo .p-modal-head {
    border-bottom: 1px solid var(--v6-line) !important;
}
#piulink-demo .p-modal-foot {
    border-top: 1px solid var(--v6-line) !important;
    background: transparent !important;
}
#piulink-demo .p-modal-group {
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 15px !important;
    box-shadow: none !important;
}
#piulink-demo #p-context {
    z-index: 40 !important;
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 14px !important;
    box-shadow: 0 14px 40px rgba(14, 35, 65, .16) !important;
}
#piulink-demo #p-overlay {
    z-index: 60 !important;
}
#piulink-demo .p-dot.offline {
    background: #94a3b8 !important;
    box-shadow: none !important;
}
#piulink-demo .p-local-badge {
    display: inline-flex;
    align-items: center;
    margin-left: 8px;
    padding: 2px 7px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    line-height: 1.3;
    background: rgba(53, 104, 235, 0.14);
    color: #3568eb;
    vertical-align: middle;
}
#piulink-demo .p-hero-text .p-local-badge {
    background: rgba(255, 255, 255, 0.2);
    color: #ffffff;
}
#piulink-demo .p-bento-label-col {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
}
#piulink-demo .p-bento-label-col small {
    font-size: 11px;
    font-weight: 400;
    color: var(--v6-sub);
    line-height: 1.35;
}
#piulink-demo .p-menu-item:hover {
    background: var(--v6-hover) !important;
}
#piulink-demo #p-toast {
    background: #152039f2 !important;
    color: #ffffff !important;
    border: none !important;
    border-radius: 12px !important;
    box-shadow: 0 8px 26px rgba(16, 25, 49, .18) !important;
}

/* Compact Footer aligned with V6.6 container */
#piulink-demo .p-footer-bar {
    width: min(1136px, 90%) !important;
    margin: auto auto 12px !important;
    padding: 12px 18px !important;
    background: var(--v6-paper) !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 14px !important;
    box-shadow: var(--v6-shadow) !important;
    color: var(--v6-sub) !important;
}
#piulink-demo .p-community-pill {
    background: var(--v6-soft) !important;
    color: var(--v6-sub) !important;
    border: 1px solid transparent !important;
    border-radius: 8px !important;
}
#piulink-demo .p-community-pill:hover {
    background: var(--v6-hover) !important;
    color: var(--v6-blue) !important;
}
#piulink-demo .p-community-pill.is-accent {
    background: var(--v6-tint) !important;
    color: var(--v6-blue) !important;
}
#piulink-demo .p-home-skill-hint {
    width: min(1136px, 90%);
    margin: 0 auto 18px;
    font-size: 12.5px;
    color: var(--v6-mute);
}

/* ==========================================================================
   V6.7 Beginner-friendly Layout Refinements
   (home step guide, host card codes-first, settings scope hint, sticky save bar)
   ========================================================================== */
.v6-step-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    font-size: 11px;
    font-weight: 700;
    line-height: 1;
    background: rgba(255, 255, 255, .22);
    color: #ffffff;
    border: 1px solid rgba(255, 255, 255, .34);
    flex: none;
}
.v6-step-badge.is-soft {
    width: 20px;
    height: 20px;
    font-size: 11.5px;
    background: var(--v6-tint);
    color: var(--v6-blue);
    border-color: transparent;
}
#piulink-demo .p-hero-card .p-eyebrow {
    gap: 8px;
    font-weight: 600;
}
#piulink-demo .p-hero-card h1 {
    font-size: clamp(24px, 2.4vw, 32px) !important;
    margin: 2px 0 4px !important;
}
.v6-hero-guide {
    margin: 0 0 6px;
    max-width: 560px;
    font-size: 12.5px;
    line-height: 1.55;
    color: rgba(232, 241, 255, .84);
}
.v6-hero-remember {
    display: inline-flex;
    align-items: center;
    align-self: flex-start;
    gap: 6px;
    margin-top: 2px;
    font-size: 12px;
    color: rgba(232, 241, 255, .82);
    cursor: pointer;
    user-select: none;
}
.v6-hero-remember input {
    margin: 0;
    accent-color: #ffffff;
}

/* 我的设备: usage tip + friendly empty state */
#piulink-demo .p-section-head {
    gap: 12px;
}
.v6-section-tip {
    min-width: 0;
    font-size: 12px;
    font-weight: 450;
    letter-spacing: 0;
    color: var(--v6-mute);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
#piulink-demo .p-device-grid {
    max-height: 252px;
}
.v6-dev-empty {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 16px 18px;
    border-radius: 14px;
    border: 1px dashed var(--v6-line);
    background: var(--v6-paper);
}
.v6-dev-empty-icon {
    width: 40px;
    height: 40px;
    border-radius: 12px;
    background: var(--v6-tint);
    color: var(--v6-blue);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
}
.v6-dev-empty-copy {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
}
.v6-dev-empty-copy strong {
    font-size: 13.5px;
    font-weight: 620;
    color: var(--v6-text);
}
.v6-dev-empty-copy small {
    font-size: 12px;
    line-height: 1.5;
    color: var(--v6-sub);
}

/* 让别人控制本机: remote code + password first, compact QR row below */
#piulink-demo .p-host-home-card {
    min-height: 0;
    padding-top: 20px !important;
}
#piulink-demo .p-host-home-head h2 {
    display: inline-flex;
    align-items: center;
    gap: 8px;
}
.v6-host-hint {
    margin: 0 0 12px;
    font-size: 12.5px;
    line-height: 1.55;
    color: var(--v6-sub);
}
#piulink-demo .p-host-home-card > .v6-host-code-box { order: 1; }
#piulink-demo .p-host-home-card > .v6-host-center { order: 2; }
#piulink-demo .p-host-home-card > .v6-host-actions { order: 3; }
#piulink-demo .p-host-home-card > .p-host-footer-rows { order: 4; }
#piulink-demo .p-host-home-card .v6-host-code-box {
    padding: 12px 14px;
    margin-bottom: 14px;
}
.v6-host-code-val.is-primary {
    font-size: 18px;
    letter-spacing: 1px;
    color: var(--v6-blue);
}
#piulink-demo .p-host-home-card .v6-host-center {
    flex: none;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    grid-auto-rows: auto;
    align-items: center;
    align-content: center;
    justify-items: start;
    column-gap: 14px;
    row-gap: 3px;
    text-align: left;
    padding: 2px 0 14px;
}
#piulink-demo .p-host-home-card .v6-host-center > .p-qr-inline-frame,
#piulink-demo .p-host-home-card .v6-host-center > .p-qr-inline-wait,
#piulink-demo .p-host-home-card .v6-host-center > .v6-host-art {
    grid-row: 1 / span 3;
    margin: 0;
}
#piulink-demo .p-host-home-card .p-qr-inline-frame {
    width: 116px;
    height: 116px;
    padding: 6px;
    border-radius: 12px;
}
#piulink-demo .p-host-home-card .p-qr-inline-frame svg {
    width: 100%;
    height: 100%;
    display: block;
}
#piulink-demo .p-host-home-card .p-qr-inline-wait {
    width: 116px;
    height: 116px;
    padding: 10px;
}
#piulink-demo .p-host-home-card .v6-host-art {
    width: 104px;
}
#piulink-demo .p-host-home-card .v6-host-status {
    justify-content: flex-start;
    text-align: left;
}
.v6-host-scan-tip {
    font-size: 11.5px;
    line-height: 1.45;
    color: var(--v6-mute);
}

/* Settings: plain-language scope hint, inline device picker, sticky section titles */
#piulink-demo #p-home-content {
    /* #p-home is the only scroller; keep this wrapper non-scrolling so sticky bars work */
    overflow: visible;
}
.v6-set-top {
    margin-bottom: 14px;
}
.v6-scope-hint {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin: 0 0 22px;
    padding: 10px 14px;
    border-radius: 12px;
    background: var(--v6-tint);
    color: var(--v6-text);
    font-size: 12.5px;
    line-height: 1.55;
}
.v6-scope-hint svg {
    flex: none;
    margin-top: 2px;
    color: var(--v6-blue);
}
.v6-target-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 16px;
    padding: 12px 16px;
    margin-bottom: 22px;
}
.v6-target-copy {
    flex: 1 1 260px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
}
.v6-target-copy strong {
    font-size: 13.5px;
    color: var(--v6-text);
}
#piulink-demo .v6-target-copy small {
    margin: 0 !important;
}
#piulink-demo select.p-field.v6-target-select {
    width: auto !important;
    flex: 0 1 340px;
    min-width: 260px;
    max-width: 380px;
}
.sec-meta {
    position: sticky;
    top: 14px;
}
.v6-collapse-row {
    width: 100%;
    background: transparent;
    border: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
}
#piulink-demo .p-cockpit-client-card .p-modal-foot.v6-sticky-foot {
    position: sticky;
    bottom: 0;
    z-index: 5;
    align-items: center;
    justify-content: space-between !important;
    margin-top: 22px !important;
    padding: 12px 16px !important;
    border: 1px solid var(--v6-line) !important;
    border-radius: 14px;
    background: var(--v6-glass);
    backdrop-filter: blur(12px);
    box-shadow: 0 -6px 18px rgba(8, 14, 28, .10);
}
.v6-foot-note {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    color: var(--v6-sub);
}
.v6-foot-note svg {
    flex: none;
    color: var(--v6-live);
}
@media (max-width: 900px) {
    .sec-meta {
        position: static;
    }
    .v6-section-tip {
        display: none;
    }
}

/* ==========================================================================
   V6.7 Visual Polish (ambient depth, glass highlights, credential tiles)
   ========================================================================== */
#piulink-demo #p-home {
    background:
        radial-gradient(1100px 520px at 12% -12%, rgba(50, 97, 231, .09), transparent 62%),
        radial-gradient(900px 460px at 106% -8%, rgba(8, 127, 96, .05), transparent 60%),
        var(--v6-bg);
}
#piulink-demo[data-piu-theme="dark"] #p-home {
    background:
        radial-gradient(1100px 560px at 10% -14%, rgba(64, 112, 255, .20), transparent 62%),
        radial-gradient(900px 480px at 108% -6%, rgba(99, 223, 182, .07), transparent 60%),
        var(--v6-bg);
}
.v6-mainnav .v6-navbtn.is-on::after {
    box-shadow: 0 0 12px rgba(120, 160, 255, .55);
}

/* Glass surfaces: soft top highlight + deeper ambient shadow */
#piulink-demo .p-host-home-card,
#piulink-demo .v6-card-rows,
#piulink-demo .v6-card-pad,
#piulink-demo .p-bento-card,
#piulink-demo .p-host-status-bar,
#piulink-demo .v6-surface {
    box-shadow: 0 10px 28px rgba(22, 44, 83, .06), 0 1px 3px rgba(22, 44, 83, .04) !important;
}
#piulink-demo[data-piu-theme="dark"] .p-host-home-card,
#piulink-demo[data-piu-theme="dark"] .v6-card-rows,
#piulink-demo[data-piu-theme="dark"] .v6-card-pad,
#piulink-demo[data-piu-theme="dark"] .p-bento-card,
#piulink-demo[data-piu-theme="dark"] .p-host-status-bar,
#piulink-demo[data-piu-theme="dark"] .v6-surface {
    background: linear-gradient(180deg, rgba(255, 255, 255, .03), rgba(255, 255, 255, 0) 42%), var(--v6-paper) !important;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, .05), 0 14px 34px rgba(2, 6, 16, .30) !important;
}

/* Hero: richer depth, glowing focus rings, icon eye toggle */
#piulink-demo .p-hero-card {
    box-shadow: 0 18px 42px rgba(18, 54, 121, .28), inset 0 1px 0 rgba(255, 255, 255, .14) !important;
}
.v6-hero-code-input:focus,
.v6-hero-pwd-input:focus {
    box-shadow: 0 0 0 3px rgba(255, 255, 255, .14);
}
#piulink-demo .p-hero-card #p-connect-main.p-primary {
    box-shadow: 0 8px 22px rgba(3, 28, 73, .34) !important;
}
.v6-hero-eye-btn {
    width: 32px;
    padding: 0;
}
.v6-hero-eye-btn svg {
    display: block;
}

/* 我的设备: count pill, lifted cards, glossy device tiles */
.v6-count {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 22px;
    height: 20px;
    padding: 0 7px;
    margin-left: 8px;
    border-radius: 999px;
    background: var(--v6-soft);
    color: var(--v6-sub);
    font-size: 12px;
    font-weight: 620;
    vertical-align: 2px;
}
#piulink-demo .p-device-card {
    transition: transform .16s var(--v6-ease), border-color .16s ease, box-shadow .16s ease, background-color .16s ease;
}
#piulink-demo[data-piu-theme="dark"] .p-device-card {
    background: linear-gradient(180deg, rgba(255, 255, 255, .035), rgba(255, 255, 255, 0)), var(--v6-paper) !important;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, .04) !important;
}
#piulink-demo .p-device-card:hover {
    transform: translateY(-1px);
    border-color: rgba(92, 135, 255, .45) !important;
    box-shadow: 0 10px 24px rgba(12, 24, 56, .18) !important;
}
#piulink-demo .p-device-main {
    grid-template-columns: 34px minmax(0, 1fr) auto;
}
.v6-dev-thumb {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    background: linear-gradient(140deg, #3d6cf0 0%, #7aa5ff 100%);
    box-shadow: 0 4px 12px rgba(49, 95, 223, .32), inset 0 1px 0 rgba(255, 255, 255, .28);
}
#piulink-demo .v6-dev-connect:hover:not(:disabled) {
    background: var(--v6-primary) !important;
    color: #ffffff !important;
}

/* 让别人控制本机: credential tiles + tinted QR panel + primary copy action */
#piulink-demo .p-host-home-card .v6-host-code-box {
    background: transparent;
    border: none;
    padding: 0;
    gap: 8px;
}
.v6-host-code-row.is-cred {
    position: relative;
    flex-wrap: wrap;
    row-gap: 2px;
    padding: 7px 10px 6px 16px;
    border-radius: 12px;
    background: var(--v6-soft);
    border: 1px solid var(--v6-line);
    overflow: hidden;
}
.v6-host-code-row.is-cred::before {
    content: "";
    position: absolute;
    left: 0;
    top: 10px;
    bottom: 10px;
    width: 3px;
    border-radius: 0 3px 3px 0;
    background: linear-gradient(180deg, #6b96ff, #3261e7);
}
.v6-host-code-row.is-cred .v6-host-code-label {
    flex-basis: 100%;
    font-size: 11.5px;
    letter-spacing: .4px;
    color: var(--v6-mute);
}
.v6-host-code-row.is-cred .v6-host-code-val.is-primary {
    text-align: left;
    font-size: 21px;
    line-height: 1.25;
}
.v6-host-code-row.is-cred .v6-host-code-val.is-masked {
    font-size: 17px;
    letter-spacing: 3px;
    color: var(--v6-sub);
}
.v6-host-code-row.is-cred .v6-host-temp-input {
    height: 30px;
}
#piulink-demo .p-host-home-card .v6-host-code-box > .v6-host-code-row:not(.is-cred) {
    padding: 0 4px;
}
#piulink-demo .p-host-home-card .v6-host-code-box > .v6-host-code-row.is-cred + .v6-host-code-row:not(.is-cred) {
    margin-top: 4px;
}
#piulink-demo .p-host-home-card .v6-host-center {
    padding: 12px;
    margin-bottom: 14px;
    border-radius: 14px;
    border: 1px solid var(--v6-line);
    background: linear-gradient(135deg, rgba(50, 97, 231, .10), rgba(99, 223, 182, .05));
}
#piulink-demo .p-host-home-card .p-qr-inline-frame {
    width: 96px;
    height: 96px;
    padding: 6px;
    border: none;
    border-radius: 12px;
    box-shadow: 0 6px 16px rgba(0, 0, 0, .18);
}
#piulink-demo .p-host-home-card .p-qr-inline-wait {
    width: 96px;
    height: 96px;
}
#piulink-demo .p-host-home-card .v6-host-art {
    width: 96px;
}
#piulink-demo .p-host-home-card .v6-host-status {
    align-items: flex-start;
    font-size: 12px;
    line-height: 1.45;
}
#piulink-demo .p-host-home-card .v6-host-status .p-dot {
    margin-top: 5px;
    flex: none;
}
.v6-host-scan-tip {
    display: inline-flex;
    align-items: flex-start;
    gap: 5px;
    margin-top: 4px;
}
.v6-host-scan-tip svg {
    flex: none;
    margin-top: 2px;
    color: var(--v6-blue);
}
#piulink-demo .p-btn.p-tint.v6-host-copy-btn {
    background: linear-gradient(135deg, #4272f2, #2f59d9) !important;
    color: #ffffff !important;
    border: none !important;
    box-shadow: 0 6px 16px rgba(50, 97, 231, .28);
}
#piulink-demo .p-btn.p-tint.v6-host-copy-btn:hover:not(:disabled) {
    background: linear-gradient(135deg, #5080ff, #3563e6) !important;
}

/* Settings: clearer active states, accent section titles, glowing save */
.v6-roleseg button.is-on {
    background: var(--v6-tint);
    color: var(--v6-blue);
    box-shadow: inset 0 0 0 1px rgba(92, 135, 255, .30), 0 2px 8px rgba(20, 40, 90, .12);
}
.v6-subtabs button.is-on {
    box-shadow: inset 0 0 0 1px rgba(92, 135, 255, .24);
}
.v6-scope-hint {
    background: linear-gradient(90deg, rgba(50, 97, 231, .16), rgba(50, 97, 231, .04));
    border: 1px solid rgba(92, 135, 255, .22);
}
.sec-meta h2 {
    display: flex;
    align-items: center;
    gap: 8px;
}
.sec-meta h2::before {
    content: "";
    flex: none;
    width: 4px;
    height: 15px;
    border-radius: 3px;
    background: linear-gradient(180deg, #6b96ff, #3261e7);
}
#piulink-demo .p-cockpit-client-card .p-modal-foot.v6-sticky-foot .p-btn.p-primary {
    box-shadow: 0 6px 16px rgba(50, 97, 231, .32);
}

/* ==========================================================================
   V6.7 Palette Unification (legacy Glacier-teal accents -> V6.6 blue)
   ========================================================================== */
#piulink-demo,
#piulink-demo[data-piu-theme="light"],
#piulink-demo[data-piu-theme="dark"] {
    --piu-primary: var(--v6-primary);
    --piu-primary-hover: var(--v6-primary-hover);
    --piu-on-primary: #ffffff;
}
#piulink-demo .p-theme-card {
    border-radius: 14px;
    transition: border-color .16s ease, box-shadow .16s ease, transform .16s var(--v6-ease);
}
#piulink-demo .p-theme-card:hover {
    transform: translateY(-1px);
}
#piulink-demo .p-theme-card.is-active {
    border-color: var(--v6-primary);
    box-shadow: 0 0 0 3px rgba(50, 97, 231, .22);
}
#piulink-demo .p-theme-check {
    background: var(--v6-primary);
    color: #ffffff;
}
#piulink-demo .p-theme-thumb {
    border-color: rgba(120, 140, 180, .22);
}
#piulink-demo .p-theme-thumb.is-light {
    background: linear-gradient(135deg, #e3e9f5, #f7f9fd);
}
#piulink-demo .p-theme-thumb.is-dark {
    background: linear-gradient(135deg, #0e1420, #1b2436);
}
#piulink-demo .p-theme-thumb.is-system {
    background: linear-gradient(110deg, #e3e9f5 0%, #f7f9fd 50%, #0e1420 50.2%, #1b2436 100%);
}
#piulink-demo .p-theme-mini-card {
    background-color: rgba(255, 255, 255, .86);
    border-color: rgba(200, 212, 236, .9);
}
#piulink-demo .p-theme-mini-card:first-child {
    background-image: linear-gradient(#3261e7, #3261e7), linear-gradient(rgba(50, 97, 231, .18), rgba(50, 97, 231, .18));
    background-size: 42% 4px, 64% 4px;
    background-position: 8px 9px, 8px 18px;
    background-repeat: no-repeat;
}
#piulink-demo .p-theme-thumb.is-dark .p-theme-mini-card,
#piulink-demo .p-theme-thumb.is-system .p-theme-mini-card:last-child {
    background-color: rgba(36, 48, 70, .92);
    border-color: rgba(255, 255, 255, .08);
}
#piulink-demo .p-theme-thumb.is-dark .p-theme-mini-card:first-child {
    background-image: linear-gradient(#7aa5ff, #7aa5ff), linear-gradient(rgba(122, 165, 255, .22), rgba(122, 165, 255, .22));
}

/* ==========================================================================
   V6.6 Responsive Alignment (2K/4K wide monitors + narrow windows)
   ========================================================================== */
@media (min-width: 1500px) and (min-height: 920px) {
    .v6-topinner,
    .v6-container,
    .v6-setbody,
    .v6-files-page,
    #piulink-demo .p-home-shell,
    #piulink-demo .p-cockpit-shell,
    #piulink-demo .p-footer-bar,
    #piulink-demo .p-home-skill-hint {
        max-width: 1250px !important;
        width: 84% !important;
    }
    #piulink-demo .p-home-top {
        gap: 30px !important;
    }
}

@media (max-width: 1050px) {
    .v6-topinner,
    .v6-container,
    .v6-setbody,
    .v6-files-page,
    #piulink-demo .p-home-shell,
    #piulink-demo .p-cockpit-shell,
    #piulink-demo .p-footer-bar,
    #piulink-demo .p-home-skill-hint {
        width: 93% !important;
    }
    .v6-mainnav .v6-navbtn {
        padding: 0 14px;
    }
}

@media (max-width: 900px) {
    #piulink-demo .p-home-top,
    .sec-row {
        grid-template-columns: minmax(0, 1fr) !important;
    }
    .sec-row {
        gap: 12px;
    }
    .v6-check-btn span:not(.v6-check-dot) {
        display: none;
    }
    .v6-check-btn {
        padding: 0 9px;
        gap: 0;
    }
}

@media (max-width: 740px) {
    .v6-mainnav {
        position: static;
        transform: none;
    }
    .v6-mainnav .v6-navbtn {
        padding: 0 10px;
        font-size: 13px;
    }
}

/* Invisible edge/corner resize handles for frameless WebView2 window */
#piulink-demo .p-resize-edge {
    position: fixed;
    z-index: 9999;
    background: transparent;
    user-select: none;
    -webkit-user-select: none;
    touch-action: none;
}
#piulink-demo .p-resize-n  { top: 0; left: 10px; right: 10px; height: 4px; cursor: ns-resize; }
#piulink-demo .p-resize-s  { bottom: 0; left: 10px; right: 10px; height: 4px; cursor: ns-resize; }
#piulink-demo .p-resize-w  { left: 0; top: 10px; bottom: 10px; width: 4px; cursor: ew-resize; }
#piulink-demo .p-resize-e  { right: 0; top: 10px; bottom: 10px; width: 4px; cursor: ew-resize; }
#piulink-demo .p-resize-nw { top: 0; left: 0; width: 10px; height: 10px; cursor: nwse-resize; }
#piulink-demo .p-resize-ne { top: 0; right: 0; width: 10px; height: 10px; cursor: nesw-resize; }
#piulink-demo .p-resize-sw { bottom: 0; left: 0; width: 10px; height: 10px; cursor: nesw-resize; }
#piulink-demo .p-resize-se { bottom: 0; right: 0; width: 10px; height: 10px; cursor: nwse-resize; }
"#;
