/// PiuLink Matte Glass (雾面玻璃) design system CSS for Windows Desktop Dioxus & macOS WebKit UI.
pub const PIULINK_THEME_CSS: &str = r#"
html, body, #main {
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  background: #0E151B;
  color: #F1F5F9;
  font-family: Inter, "Segoe UI", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased;
  overflow: hidden;
  user-select: none;
}

#piulink-demo,
#piulink-app {
  color-scheme: light;
  --piu-bg: #eef2f0;
  --piu-bg-cool: #bcd1d7;
  --piu-bg-warm: #f4f1ea;
  --piu-glass-l0: radial-gradient(ellipse at 24% 18%, #dce9ec 0%, #eef2f0 72%);
  --piu-glass-l1: rgba(255, 255, 255, 0.72);
  --piu-glass-l2: rgba(22, 30, 36, 0.78);
  --piu-glass-l3: rgba(255, 255, 255, 0.88);
  --piu-glass-l4: rgba(20, 28, 34, 0.72);
  --piu-blur-l1: 32px;
  --piu-blur-l2: 36px;
  --piu-blur-l3: 28px;
  --piu-blur-l4: 20px;
  --piu-edge-l1: rgba(255, 255, 255, 0.65);
  --piu-edge-l2: rgba(255, 255, 255, 0.16);
  --piu-edge-l3: rgba(255, 255, 255, 0.78);
  --piu-edge-l4: rgba(255, 255, 255, 0.12);
  --piu-shadow-l1: 0 24px 64px rgba(30, 58, 65, 0.12);
  --piu-shadow-l2: 0 20px 56px rgba(0, 0, 0, 0.55);
  --piu-shadow-l3: 0 16px 40px rgba(30, 58, 65, 0.16);
  --piu-shadow-l4: 0 8px 24px rgba(0, 0, 0, 0.35);
  --piu-accent-glacier: #234B53;
  --piu-on-glacier: #ffffff;
  --piu-surface-control: rgba(35, 75, 83, 0.08);
  --piu-border-hairline: rgba(35, 75, 83, 0.12);
  --piu-text-primary: #1F3238;
  --piu-text-secondary: #566B73;
  --piu-ok: #15803D;
  --piu-ok-bg: rgba(74, 222, 128, 0.16);
  --piu-warn: #B45309;
  --piu-warn-bg: rgba(251, 191, 36, 0.16);
  --piu-danger: #DC2626;
  --piu-danger-bg: rgba(248, 113, 113, 0.16);
  --ink: var(--piu-text-primary);
  --muted: var(--piu-text-secondary);
  --line: var(--piu-border-hairline);
  --accent: var(--piu-accent-glacier);
  --piu-primary: #234B53;
  --piu-primary-hover: #1B3B42;
  --piu-on-primary: #ffffff;
  --piu-glass: var(--piu-glass-l1);
  --piu-glass-soft: rgba(255, 255, 255, 0.56);
  --piu-glass-hover: rgba(255, 255, 255, 0.84);
  --piu-glass-edge: var(--piu-edge-l1);
  --piu-surface-elevated: var(--piu-glass-l3);
  --piu-input-bg: rgba(255, 255, 255, 0.72);
  --piu-input-border: rgba(35, 75, 83, 0.22);
  --piu-btn-secondary-bg: var(--piu-surface-control);
  --piu-btn-secondary-hover: rgba(35, 75, 83, 0.15);
  --piu-btn-secondary-border: rgba(35, 75, 83, 0.20);
  --piu-error: var(--piu-danger);
  --piu-error-bg: var(--piu-danger-bg);
  --piu-error-border: rgba(220, 38, 38, 0.28);
  --piu-focus: #234B53;
  --piu-disabled-bg: #d2e1e5;
  --piu-disabled-text: #4d646d;
  --piu-shadow: var(--piu-shadow-l1);
  --piu-shadow-soft: 0 6px 18px rgba(30, 58, 65, 0.06);
  --piu-window-wash: linear-gradient(135deg, rgba(255, 255, 255, 0.62) 0%, rgba(247, 250, 248, 0.52) 45%, rgba(238, 245, 244, 0.46) 100%);
  --piu-solid-window: #edf3f3;
  --piu-solid-card: #f4f8f7;
  --piu-solid-modal: #f5f9f8;
  --piu-solid-overlay: rgba(24, 42, 52, 0.45);
  --piu-radius-panel: 24px;
  --piu-radius-drawer: 22px;
  --piu-radius-modal: 20px;
  --piu-radius-tile: 18px;
  --piu-radius-popover: 16px;
  --piu-radius-menu: 16px;
  --piu-radius-control: 12px;
  --piu-radius-pill: 999px;
  --piu-blur: var(--piu-blur-l1);
  --piu-max-content: 1120px;
  position: relative;
  isolation: isolate;
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  color: var(--ink);
  font: 13px/1.5 Inter, "Segoe UI", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif;
  outline: none;
}

#piulink-demo[data-piu-theme="dark"],
#piulink-app[data-piu-theme="dark"] {
  color-scheme: dark;
  --piu-bg: #0E151B;
  --piu-bg-cool: #16222B;
  --piu-bg-warm: #121D24;
  --piu-glass-l0: radial-gradient(ellipse at 24% 18%, #16222B 0%, #0E151B 72%);
  --piu-glass-l1: rgba(22, 34, 43, 0.78);
  --piu-glass-l2: rgba(22, 34, 43, 0.86);
  --piu-glass-l3: rgba(28, 42, 51, 0.90);
  --piu-glass-l4: rgba(14, 21, 27, 0.78);
  --piu-blur-l1: 32px;
  --piu-blur-l2: 36px;
  --piu-blur-l3: 28px;
  --piu-blur-l4: 20px;
  --piu-edge-l1: rgba(255, 255, 255, 0.14);
  --piu-edge-l2: rgba(255, 255, 255, 0.14);
  --piu-edge-l3: rgba(255, 255, 255, 0.18);
  --piu-edge-l4: rgba(255, 255, 255, 0.14);
  --piu-shadow-l1: 0 24px 64px rgba(0, 0, 0, 0.45);
  --piu-shadow-l2: 0 20px 56px rgba(0, 0, 0, 0.55);
  --piu-shadow-l3: 0 16px 40px rgba(0, 0, 0, 0.60);
  --piu-shadow-l4: 0 8px 24px rgba(0, 0, 0, 0.35);
  --piu-accent-glacier: #8EC5D0;
  --piu-on-glacier: #0F1C22;
  --piu-surface-control: rgba(28, 42, 51, 0.76);
  --piu-border-hairline: rgba(255, 255, 255, 0.094);
  --piu-text-primary: #F1F5F9;
  --piu-text-secondary: #B8CBD9;
  --piu-ok: #4ADE80;
  --piu-ok-bg: rgba(74, 222, 128, 0.14);
  --piu-warn: #FBBF24;
  --piu-warn-bg: rgba(251, 191, 36, 0.14);
  --piu-danger: #F87171;
  --piu-danger-bg: rgba(248, 113, 113, 0.16);
  --ink: var(--piu-text-primary);
  --muted: var(--piu-text-secondary);
  --line: var(--piu-border-hairline);
  --accent: var(--piu-accent-glacier);
  --piu-primary: var(--piu-accent-glacier);
  --piu-primary-hover: #A5D5DF;
  --piu-on-primary: var(--piu-on-glacier);
  --piu-glass: var(--piu-glass-l1);
  --piu-glass-soft: rgba(24, 32, 38, 0.62);
  --piu-glass-hover: rgba(34, 46, 55, 0.84);
  --piu-glass-edge: var(--piu-edge-l1);
  --piu-surface-elevated: var(--piu-glass-l3);
  --piu-input-bg: rgba(14, 21, 27, 0.72);
  --piu-input-border: rgba(255, 255, 255, 0.14);
  --piu-btn-secondary-bg: var(--piu-surface-control);
  --piu-btn-secondary-hover: rgba(255, 255, 255, 0.14);
  --piu-btn-secondary-border: rgba(255, 255, 255, 0.14);
  --piu-error: var(--piu-danger);
  --piu-error-bg: var(--piu-danger-bg);
  --piu-error-border: rgba(248, 113, 113, 0.28);
  --piu-focus: var(--piu-accent-glacier);
  --piu-disabled-bg: #263540;
  --piu-disabled-text: #7A90A0;
  --piu-shadow: var(--piu-shadow-l1);
  --piu-shadow-soft: 0 8px 24px rgba(0, 0, 0, 0.28);
  --piu-window-wash: var(--piu-glass-l0);
  --piu-solid-window: #0E151B;
  --piu-solid-card: #16222B;
  --piu-solid-modal: #1C2A33;
  --piu-solid-overlay: rgba(8, 14, 18, 0.64);
}

@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"],
  #piulink-app[data-piu-theme="system"] {
    color-scheme: dark;
    --piu-bg: #0E151B;
    --piu-bg-cool: #16222B;
    --piu-bg-warm: #121D24;
    --piu-glass-l0: radial-gradient(ellipse at 24% 18%, #16222B 0%, #0E151B 72%);
    --piu-glass-l1: rgba(22, 34, 43, 0.78);
    --piu-glass-l2: rgba(22, 34, 43, 0.86);
    --piu-glass-l3: rgba(28, 42, 51, 0.90);
    --piu-glass-l4: rgba(14, 21, 27, 0.78);
    --piu-blur-l1: 32px;
    --piu-blur-l2: 36px;
    --piu-blur-l3: 28px;
    --piu-blur-l4: 20px;
    --piu-edge-l1: rgba(255, 255, 255, 0.14);
    --piu-edge-l2: rgba(255, 255, 255, 0.14);
    --piu-edge-l3: rgba(255, 255, 255, 0.18);
    --piu-edge-l4: rgba(255, 255, 255, 0.14);
    --piu-shadow-l1: 0 24px 64px rgba(0, 0, 0, 0.45);
    --piu-shadow-l2: 0 20px 56px rgba(0, 0, 0, 0.55);
    --piu-shadow-l3: 0 16px 40px rgba(0, 0, 0, 0.60);
    --piu-shadow-l4: 0 8px 24px rgba(0, 0, 0, 0.35);
    --piu-accent-glacier: #8EC5D0;
    --piu-on-glacier: #0F1C22;
    --piu-surface-control: rgba(28, 42, 51, 0.76);
    --piu-border-hairline: rgba(255, 255, 255, 0.094);
    --piu-text-primary: #F1F5F9;
    --piu-text-secondary: #B8CBD9;
    --piu-ok: #4ADE80;
    --piu-ok-bg: rgba(74, 222, 128, 0.14);
    --piu-warn: #FBBF24;
    --piu-warn-bg: rgba(251, 191, 36, 0.14);
    --piu-danger: #F87171;
    --piu-danger-bg: rgba(248, 113, 113, 0.16);
    --ink: var(--piu-text-primary);
    --muted: var(--piu-text-secondary);
    --line: var(--piu-border-hairline);
    --accent: var(--piu-accent-glacier);
    --piu-primary: var(--piu-accent-glacier);
    --piu-primary-hover: #A5D5DF;
    --piu-on-primary: var(--piu-on-glacier);
    --piu-glass: var(--piu-glass-l1);
    --piu-glass-soft: rgba(24, 32, 38, 0.62);
    --piu-glass-hover: rgba(34, 46, 55, 0.84);
    --piu-glass-edge: var(--piu-edge-l1);
    --piu-surface-elevated: var(--piu-glass-l3);
    --piu-input-bg: rgba(14, 21, 27, 0.72);
    --piu-input-border: rgba(255, 255, 255, 0.14);
    --piu-btn-secondary-bg: var(--piu-surface-control);
    --piu-btn-secondary-hover: rgba(255, 255, 255, 0.14);
    --piu-btn-secondary-border: rgba(255, 255, 255, 0.14);
    --piu-error: var(--piu-danger);
    --piu-error-bg: var(--piu-danger-bg);
    --piu-error-border: rgba(248, 113, 113, 0.28);
    --piu-focus: var(--piu-accent-glacier);
    --piu-disabled-bg: #263540;
    --piu-disabled-text: #7A90A0;
    --piu-shadow: var(--piu-shadow-l1);
    --piu-shadow-soft: 0 8px 24px rgba(0, 0, 0, 0.28);
    --piu-window-wash: var(--piu-glass-l0);
    --piu-solid-window: #0E151B;
    --piu-solid-card: #16222B;
    --piu-solid-modal: #1C2A33;
    --piu-solid-overlay: rgba(8, 14, 18, 0.64);
  }
}

@media (min-width: 1920px) {
  #piulink-demo,
  #piulink-app {
    --piu-max-content: 1200px;
  }
}

#piulink-demo *, #piulink-demo *::before, #piulink-demo *::after {
  box-sizing: border-box;
}

#piulink-demo [hidden] { display: none !important; }
#piulink-demo button, #piulink-demo input, #piulink-demo select, #piulink-demo textarea { font: inherit; color: inherit; }
:where(#piulink-demo button) {
  min-height: 36px;
  border-radius: var(--piu-radius-control);
  border: 0;
  touch-action: manipulation;
  -webkit-tap-highlight-color: transparent;
  cursor: pointer;
  color: inherit;
  transition: background .14s cubic-bezier(.2, 0, 0, 1), transform .14s cubic-bezier(.2, 0, 0, 1), box-shadow .18s cubic-bezier(.2, 0, 0, 1), border-color .14s ease;
}
#piulink-demo button:disabled { cursor: not-allowed; opacity: .78; }
#piulink-demo button:active:not(:disabled) { transform: scale(.982); }
#piulink-demo :focus { outline: none; }
#piulink-demo :focus-visible { outline: 2px solid var(--piu-focus); outline-offset: 2px; }
#piulink-demo svg { stroke-width: 1.7; flex: none; vertical-align: middle; }
#piulink-demo h1, #piulink-demo h2, #piulink-demo h3, #piulink-demo p { margin: 0; }
#piulink-demo h3 { font-size: 15px; }
#piulink-demo small { font-size: 11.5px; }

#p-stage {
  position: relative;
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background: var(--piu-bg);
  isolation: isolate;
}

.p-wallpaper {
  position: absolute;
  inset: -7%;
  overflow: hidden;
  pointer-events: none;
  background: linear-gradient(132deg, var(--piu-bg-cool) 0%, var(--piu-bg) 48%, var(--piu-bg-warm) 100%);
  transform: translate(0, 0) scale(1.04);
  transition: transform 1.7s cubic-bezier(.22, .65, .25, 1), background .24s ease;
}
.p-wallpaper-fold { position: absolute; transition: background .24s ease, opacity .24s ease; }
.p-fold-cool {
  width: 99%; height: 132%; left: -57%; top: 9%;
  border-radius: 43% 49% 45% 48%;
  transform: rotate(-24deg);
  background: linear-gradient(113deg, #385b66 8%, #547680 47%, #afc6cc 90%);
  box-shadow: inset -18px -2px 30px #e9f4f338, 35px 18px 70px #314c4e15;
}
.p-fold-light {
  width: 115%; height: 135%; left: 20%; top: -90%;
  border-radius: 45% 48% 44% 47%;
  transform: rotate(17deg);
  background: linear-gradient(145deg, #ede9e2 20%, #f6f3ed 67%, #c4c3ba 100%);
  box-shadow: 0 13px 30px #3b5c5914, inset 0 -2px 0 #ffffff75;
}
.p-fold-warm {
  width: 110%; height: 98%; right: -52%; bottom: -72%;
  border-radius: 48% 51% 45% 41%;
  transform: rotate(-16deg);
  background: linear-gradient(120deg, #d7ddde 0%, #ebeef0 50%, #f6f7f7 95%);
  box-shadow: 0 -15px 40px #69766f0c, inset 0 2px 0 #ffffff66;
}
#piulink-demo[data-piu-theme="dark"] .p-wallpaper,
#piulink-app[data-piu-theme="dark"] .p-wallpaper {
  background:
    radial-gradient(ellipse at 24% 18%, rgba(44, 96, 112, 0.38) 0%, transparent 56%),
    radial-gradient(ellipse at 82% 78%, rgba(30, 74, 90, 0.30) 0%, transparent 58%),
    radial-gradient(ellipse at 24% 18%, #16222B 0%, #0E151B 72%);
}
#piulink-demo[data-piu-theme="dark"] .p-fold-cool,
#piulink-app[data-piu-theme="dark"] .p-fold-cool {
  background: linear-gradient(118deg, rgba(22, 58, 70, 0.42) 10%, rgba(34, 82, 96, 0.28) 52%, rgba(46, 102, 116, 0.16) 92%);
  box-shadow: inset -18px -2px 30px rgba(142, 197, 208, 0.08), 35px 18px 70px rgba(0, 0, 0, 0.35);
}
#piulink-demo[data-piu-theme="dark"] .p-fold-light,
#piulink-app[data-piu-theme="dark"] .p-fold-light {
  background: linear-gradient(145deg, rgba(24, 48, 58, 0.36) 20%, rgba(34, 62, 74, 0.24) 65%, rgba(16, 28, 36, 0.18) 100%);
  box-shadow: 0 13px 30px rgba(0, 0, 0, 0.25), inset 0 -2px 0 rgba(255, 255, 255, 0.04);
}
#piulink-demo[data-piu-theme="dark"] .p-fold-warm,
#piulink-app[data-piu-theme="dark"] .p-fold-warm {
  background: linear-gradient(120deg, rgba(20, 42, 52, 0.32) 0%, rgba(28, 54, 64, 0.22) 52%, rgba(16, 26, 34, 0.14) 95%);
  box-shadow: 0 -15px 40px rgba(0, 0, 0, 0.22);
}
@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] .p-fold-cool,
  #piulink-app[data-piu-theme="system"] .p-fold-cool {
    background: linear-gradient(118deg, #132c34 10%, #1d3c46 52%, #244650 92%);
    box-shadow: inset -18px -2px 30px rgba(144, 195, 205, 0.06), 35px 18px 70px rgba(0, 0, 0, 0.35);
  }
  #piulink-demo[data-piu-theme="system"] .p-fold-light,
  #piulink-app[data-piu-theme="system"] .p-fold-light {
    background: linear-gradient(145deg, #1a2d34 20%, #23383f 65%, #16242a 100%);
    box-shadow: 0 13px 30px rgba(0, 0, 0, 0.25), inset 0 -2px 0 rgba(255, 255, 255, 0.05);
  }
  #piulink-demo[data-piu-theme="system"] .p-fold-warm,
  #piulink-app[data-piu-theme="system"] .p-fold-warm {
    background: linear-gradient(120deg, #17272d 0%, #242d2c 52%, #1d2528 95%);
    box-shadow: 0 -15px 40px rgba(0, 0, 0, 0.22);
  }
}

#p-window {
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background: transparent;
  isolation: isolate;
  transition: opacity .2s, transform .2s;
}
#p-window::before {
  content: "";
  position: absolute;
  inset: 0;
  z-index: -1;
  border-radius: inherit;
  pointer-events: none;
  background: var(--piu-window-wash);
  -webkit-backdrop-filter: blur(var(--piu-blur)) saturate(114%);
  backdrop-filter: blur(var(--piu-blur)) saturate(114%);
}
#p-window::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 70;
  border-radius: inherit;
  pointer-events: none;
  box-shadow: inset 1px 1px 0 var(--piu-glass-edge), inset -1px -1px 0 rgba(255, 255, 255, 0.08);
}

#p-titlebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex: none;
  height: 50px;
  padding-left: clamp(24px, 2.5vw, 32px);
  background: linear-gradient(90deg, rgba(255, 255, 255, 0.14), rgba(255, 255, 255, 0.03));
  border-bottom: 1px solid var(--line);
  cursor: default;
}
.p-topbar-right {
  display: flex;
  align-items: center;
  gap: 10px;
  height: 100%;
  flex: none;
}
.p-topbar-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-right: clamp(24px, 2.5vw, 32px);
}
.p-topbar-actions.has-window-controls {
  padding-right: 4px;
}
#piulink-demo .p-topbar-actions [data-act="new"],
#piulink-demo .p-homebar [data-act="new"] {
  min-height: 32px;
  padding: 5px 13px;
  border-radius: 999px;
  background: var(--piu-glass);
  border: 1px solid var(--piu-btn-secondary-border);
  box-shadow: var(--piu-shadow-soft);
  color: var(--ink);
  font-size: 12.5px;
  font-weight: 500;
}
#piulink-demo .p-topbar-actions [data-act="new"]:hover,
#piulink-demo .p-homebar [data-act="new"]:hover { background: var(--piu-glass-hover); }
.p-brand-wrap { display: flex; align-items: center; gap: 10px; min-width: 0; }
.p-brand { display: flex; align-items: center; gap: 9px; font-weight: 600; }
#piulink-demo .p-brand-btn {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  min-height: 32px;
  padding: 4px 10px 4px 5px;
  border-radius: 11px;
  background: transparent;
  font-weight: 600;
}
#piulink-demo .p-brand-btn:hover {
  background: var(--piu-glass);
  box-shadow: inset 0 1px 0 var(--piu-glass-edge);
}
.p-brand-tag {
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  color: var(--muted);
  font-size: 11px;
  font-weight: 500;
}
.p-brand-icon {
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border-radius: 8px;
  background: var(--piu-glass);
  border: 1px solid var(--piu-glass-edge);
  box-shadow: inset 0 1px 0 var(--piu-glass-edge);
  color: var(--ink);
}
.p-window-controls { display: flex; align-items: center; height: 100%; gap: 0; }
.p-window-controls .p-icon-button { width: 44px; height: 100%; border-radius: 0; min-height: 0; }
.p-window-controls button:last-child:hover { background: #ae5550; color: white; }

#p-home {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  padding: clamp(10px, 1.8vh, 20px) clamp(24px, 4vw, 48px) 0;
  transition: filter .22s ease, opacity .22s ease, transform .24s cubic-bezier(.22, 1, .36, 1);
}
#piulink-demo:not(.p-solid) #p-window.is-modal-open #p-home {
  filter: blur(12px) saturate(1.04);
  opacity: 0.62;
  transform: scale(0.992);
  pointer-events: none;
}
#piulink-demo:not(.p-solid) #p-window.is-heavy-modal #p-home {
  filter: blur(26px) saturate(1.08);
  opacity: 0.25;
  transform: scale(0.986);
}
.p-homebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex: none;
  width: 100%;
  max-width: min(var(--piu-max-content, 1120px), 100%);
  margin-inline: auto;
}
.p-home-label {
  font-size: clamp(20px, 2vw, 24px);
  font-weight: 600;
  color: var(--ink);
  letter-spacing: -.3px;
}
.p-homebar > div { display: flex; align-items: center; gap: 10px; }
#piulink-demo .p-homebar [data-act="new"] {
  min-height: 36px;
  padding: 6px 14px;
  border-radius: 999px;
  background: var(--piu-glass);
  border: 1px solid var(--piu-btn-secondary-border);
  box-shadow: var(--piu-shadow-soft);
  color: var(--ink);
  font-size: 13px;
  font-weight: 500;
}
#piulink-demo .p-homebar [data-act="new"]:hover { background: var(--piu-glass-hover); }
.p-homebar [data-act="settings"] {
  background: var(--piu-glass);
  border: 1px solid var(--piu-btn-secondary-border);
  color: var(--ink);
  border-radius: 50%;
}
.p-settings-split { position: relative; display: inline-flex; align-items: center; padding-bottom: 6px; margin-bottom: -6px; }
#piulink-demo .p-settings-trigger {
  display: inline-flex; align-items: center; gap: 6px;
  min-height: 32px; padding: 5px 11px; border-radius: 999px;
  background: var(--piu-glass-soft); border: 1px solid var(--piu-btn-secondary-border);
  box-shadow: var(--piu-shadow-soft);
  color: var(--ink);
  font-size: 12.5px; font-weight: 500;
}
#piulink-demo .p-settings-trigger:hover { background: var(--piu-glass-hover); }
#piulink-demo .p-settings-trigger.is-active {
  background: var(--piu-accent-glacier);
  border-color: transparent;
  color: var(--piu-on-glacier);
  font-weight: 600;
}
#piulink-demo .p-settings-trigger.is-active:hover {
  background: var(--piu-primary-hover);
  color: var(--piu-on-glacier);
}
.p-settings-popover {
  position: absolute; right: 0; top: 100%; z-index: 45;
  width: 248px; padding: 7px; border-radius: var(--piu-radius-menu);
  background: var(--piu-surface-elevated);
  border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(28px) saturate(135%);
  backdrop-filter: blur(28px) saturate(135%);
  box-shadow: var(--piu-shadow);
  opacity: 0; visibility: hidden; pointer-events: none;
  transform: translateY(-4px) scale(0.97);
  transition: opacity .16s ease, transform .16s ease, visibility .16s;
}
.p-settings-split:hover .p-settings-popover,
.p-settings-split:focus-within .p-settings-popover {
  opacity: 1; visibility: visible; pointer-events: auto;
  transform: translateY(0) scale(1);
}
#piulink-demo .p-settings-pop-item {
  display: flex; align-items: center; gap: 10px; width: 100%;
  padding: 9px 11px; border-radius: 10px; background: transparent; text-align: left;
}
#piulink-demo .p-settings-pop-item:hover { background: var(--line); }
.p-settings-pop-item span { flex: 1; min-width: 0; }
.p-settings-pop-item strong { display: block; font-size: 13px; font-weight: 600; }
.p-settings-pop-item small { display: block; font-size: 11px; color: var(--muted); }

#piulink-demo .p-topbar-back {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 32px;
  padding: 5px 13px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-edge-l1);
  box-shadow: inset 1px 1px 0 var(--piu-edge-l1), var(--piu-shadow-soft);
  color: var(--ink);
  font-size: 12.5px;
  font-weight: 600;
}
#piulink-demo .p-topbar-back:hover {
  background: var(--piu-glass-hover);
  border-color: var(--piu-accent-glacier);
}

/* Plan B In-Window Bento Glass Cockpit (master_2 3-region layout) */
.p-cockpit-shell {
  width: 100%;
  max-width: min(var(--piu-max-content, 1120px), 100%);
  margin: clamp(8px, 1.4vh, 14px) auto 0;
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding-bottom: 14px;
}
.p-host-status-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 12px 16px;
  padding: 14px 20px;
  border-radius: var(--piu-radius-modal);
  background: var(--piu-glass-l1);
  border: 1px solid var(--piu-edge-l1);
  -webkit-backdrop-filter: blur(var(--piu-blur-l1)) saturate(120%);
  backdrop-filter: blur(var(--piu-blur-l1)) saturate(120%);
  box-shadow: inset 1px 1px 0 var(--piu-edge-l1), var(--piu-shadow-l1);
}
.p-host-status-left {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  min-width: 0;
}
.p-host-orb {
  width: 24px;
  height: 24px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: rgba(74, 222, 128, 0.16);
  border: 1px solid rgba(74, 222, 128, 0.42);
  flex: none;
}
.p-host-orb-dot {
  width: 11px;
  height: 11px;
  border-radius: 50%;
  background: var(--piu-ok);
  box-shadow: 0 0 12px rgba(74, 222, 128, 0.72);
}
.p-host-orb.is-offline {
  background: rgba(141, 161, 176, 0.14);
  border-color: rgba(141, 161, 176, 0.30);
}
.p-host-orb.is-offline .p-host-orb-dot {
  background: var(--muted);
  box-shadow: none;
}
.p-host-machine-name {
  font-size: 20px;
  font-weight: 700;
  letter-spacing: -0.3px;
  color: var(--ink);
  line-height: 1.2;
}
.p-status-pill-ok {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 12px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-ok-bg);
  border: 1px solid rgba(74, 222, 128, 0.30);
  color: var(--piu-ok);
  font-size: 12px;
  font-weight: 500;
}
.p-status-pill-ok.is-offline {
  background: var(--piu-surface-control);
  border-color: var(--piu-edge-l1);
  color: var(--muted);
}
.p-host-status-right {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
#piulink-demo .p-host-pill-primary {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 34px;
  padding: 6px 15px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-accent-glacier);
  color: var(--piu-on-glacier);
  font-size: 12.5px;
  font-weight: 600;
}
#piulink-demo .p-host-pill-primary:hover:not(:disabled) {
  background: var(--piu-primary-hover);
}
#piulink-demo .p-host-pill-glass {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 34px;
  padding: 6px 14px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-surface-control);
  border: 1px solid var(--piu-edge-l1);
  color: var(--ink);
  font-size: 12.5px;
  font-weight: 500;
}
#piulink-demo .p-host-pill-glass:hover:not(:disabled) {
  background: var(--piu-btn-secondary-hover);
}
.p-host-service-toggle {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  font-weight: 500;
  color: var(--ink);
  cursor: pointer;
}
.p-bento-grid {
  display: grid;
  grid-template-columns: minmax(0, 48%) minmax(0, 52%);
  gap: 14px;
  align-items: stretch;
}
.p-bento-col {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
}
.p-bento-card {
  display: flex;
  flex-direction: column;
  padding: 18px 20px;
  border-radius: var(--piu-radius-modal);
  background: var(--piu-glass-l1);
  border: 1px solid var(--piu-edge-l1);
  -webkit-backdrop-filter: blur(var(--piu-blur-l1)) saturate(120%);
  backdrop-filter: blur(var(--piu-blur-l1)) saturate(120%);
  box-shadow: inset 1px 1px 0 var(--piu-edge-l1), var(--piu-shadow-l1);
  min-width: 0;
}
.p-bento-card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 15px;
  font-weight: 600;
  color: var(--ink);
  margin-bottom: 12px;
}
.p-bento-card-head svg {
  color: var(--muted);
}
.p-super-topology {
  display: grid;
  place-items: center;
  padding: 6px 0 12px;
  flex: 1;
}
.p-super-topology svg {
  width: 100%;
  max-width: 340px;
  height: auto;
}
.p-bento-toggle-pair {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 12px;
  padding: 10px 0 12px;
  border-bottom: 1px solid var(--line);
}
.p-bento-toggle-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  font-size: 13px;
  color: var(--ink);
  cursor: pointer;
}
.p-bento-vdiv {
  width: 1px;
  height: 20px;
  background: var(--line);
}
.p-bento-control-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 0 2px;
  font-size: 13px;
  color: var(--ink);
}
.p-bento-select {
  min-width: 170px;
  max-width: 62%;
  padding: 6px 11px;
  border-radius: 10px;
  background: var(--piu-surface-control);
  border: 1px solid var(--piu-edge-l1);
  color: var(--ink);
  font-size: 12.5px;
}
.p-bento-select option {
  background: var(--piu-solid-modal);
  color: var(--ink);
}
.p-bento-seg {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 3px;
  border-radius: 10px;
  background: var(--piu-surface-control);
  border: 1px solid var(--piu-edge-l1);
}
#piulink-demo .p-bento-seg-btn {
  min-height: 28px;
  padding: 4px 11px;
  border-radius: 7px;
  background: transparent;
  color: var(--muted);
  font-size: 12px;
  font-weight: 500;
}
#piulink-demo .p-bento-seg-btn:hover {
  color: var(--ink);
}
#piulink-demo .p-bento-seg-btn.is-active {
  background: var(--piu-accent-glacier);
  color: var(--piu-on-glacier);
  font-weight: 600;
}
.p-bento-device-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 12px;
}
.p-bento-device-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 0;
}
.p-bento-device-info {
  display: flex;
  align-items: center;
  gap: 9px;
  min-width: 0;
  font-size: 13px;
  color: var(--ink);
}
.p-bento-device-info strong {
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.p-bento-device-state {
  color: var(--muted);
  font-size: 12px;
  white-space: nowrap;
}
#piulink-demo .p-bento-mini-btn {
  min-height: 28px;
  padding: 4px 12px;
  border-radius: 8px;
  background: var(--piu-surface-control);
  border: 1px solid var(--piu-edge-l1);
  color: var(--ink);
  font-size: 12px;
  font-weight: 500;
}
#piulink-demo .p-bento-mini-btn:hover:not(:disabled) {
  background: var(--piu-btn-secondary-hover);
}
#piulink-demo .p-bento-mini-btn.is-danger {
  color: var(--piu-danger);
  border-color: rgba(248, 113, 113, 0.28);
}
.p-bento-sec-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px 14px;
  padding-top: 12px;
  margin-top: auto;
  border-top: 1px solid var(--line);
}
.p-bento-pwd-group {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  font-size: 13px;
  color: var(--ink);
}
.p-vigem-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 12px;
  border-radius: 9px;
  background: var(--piu-ok-bg);
  border: 1px solid rgba(74, 222, 128, 0.30);
  color: var(--piu-ok);
  font-size: 12px;
  font-weight: 500;
}
.p-bento-engine-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px 12px;
  padding-top: 12px;
  margin-top: 12px;
  border-top: 1px solid var(--line);
  font-size: 12.5px;
}
.p-bento-inline-switch {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--ink);
  cursor: pointer;
}
.p-bento-ver-group {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted);
  font-size: 12px;
}
.p-hero-status {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  margin-top: 4px;
  font-size: 13px;
  color: var(--muted);
}
.p-footer-status {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted);
  font-size: 12px;
}

/* Responsive Fluid Home Grid */
.p-home-shell {
  width: 100%;
  max-width: min(var(--piu-max-content, 1120px), 100%);
  margin: clamp(8px, 1.5vh, 18px) auto 0;
  display: flex;
  flex-direction: column;
  gap: clamp(14px, 2vh, 22px);
}
.p-home-shell.is-few-devices {
  margin: auto;
  padding-bottom: clamp(18px, 4.5vh, 46px);
}
.p-home-top {
  display: grid;
  grid-template-columns: minmax(0, 1.62fr) minmax(280px, 1fr);
  gap: clamp(16px, 2.2vw, 26px);
  align-items: stretch;
}
.p-home-shell.is-few-devices .p-home-top > .p-hero-card,
.p-home-shell.is-few-devices .p-home-top > .p-empty,
.p-home-shell.is-few-devices .p-home-top > .p-host-home-card {
  min-height: clamp(320px, 38vh, 344px);
}
.p-home-shell.is-few-devices .p-hero {
  min-height: 236px;
}
.p-home-shell.is-few-devices .p-device-art,
.p-home-shell.is-few-devices .p-display-object {
  width: clamp(168px, 18vw, 224px);
  height: clamp(128px, 13.6vw, 170px);
}
.p-home-top > .p-empty { min-height: 236px; padding: clamp(20px, 2.4vw, 28px); gap: 12px; }
@media (max-width: 920px) {
  .p-home-top,
  .p-bento-grid { grid-template-columns: 1fr; }
  .p-home-shell.is-few-devices {
    margin: 8px auto 0;
    padding-bottom: 0;
  }
  .p-home-shell.is-few-devices .p-home-top > .p-hero-card,
  .p-home-shell.is-few-devices .p-home-top > .p-empty,
  .p-home-shell.is-few-devices .p-home-top > .p-host-home-card {
    min-height: 0;
  }
  .p-home-shell.is-few-devices .p-hero { min-height: 170px; }
  .p-home-shell.is-few-devices .p-device-art,
  .p-home-shell.is-few-devices .p-display-object {
    width: clamp(132px, 16vw, 184px);
    height: clamp(100px, 12vw, 140px);
  }
  .p-footer-bar .p-community-pill:not(.p-skill-export-btn) {
    padding: 4px 9px;
    font-size: 11.5px;
  }
}
@media (max-height: 679px) {
  #p-home { padding-top: 8px; }
  .p-home-shell { gap: 12px; }
  .p-home-shell.is-few-devices {
    margin: 4px auto 0;
    padding-bottom: 0;
  }
  .p-home-shell.is-few-devices .p-home-top > .p-hero-card,
  .p-home-shell.is-few-devices .p-home-top > .p-empty,
  .p-home-shell.is-few-devices .p-home-top > .p-host-home-card {
    min-height: 0;
  }
  .p-hero-card, .p-host-home-card { padding: 16px 20px; }
  .p-home-shell.is-few-devices .p-hero, .p-hero { min-height: 150px; }
  .p-footer-bar { padding: 8px 0 10px; }
}
#p-home-content {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  flex-direction: column;
  padding: 10px 0 18px;
  scrollbar-width: thin;
  scrollbar-color: var(--line) transparent;
}

.p-eyebrow { display: flex; align-items: center; gap: 7px; color: var(--muted); font-size: 13px; margin-bottom: 8px; }
.p-status { display: inline-flex; align-items: center; gap: 6px; color: #42735d; }
#piulink-demo[data-piu-theme="dark"] .p-status,
#piulink-app[data-piu-theme="dark"] .p-status { color: #8ad1ae; }
@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] .p-status,
  #piulink-app[data-piu-theme="system"] .p-status { color: #8ad1ae; }
}
.p-status.offline { color: var(--muted); }
.p-dot { display: inline-block; flex: none; width: 6px; height: 6px; border-radius: 50%; background: #9ba5a8; }
#piulink-demo[data-piu-theme="dark"] .p-dot.online,
#piulink-app[data-piu-theme="dark"] .p-dot.online { background: var(--piu-ok); box-shadow: 0 0 8px rgba(74, 222, 128, 0.55); }
.p-dot.online { background: #4ADE80; }
.p-dot.pending, .p-dot.warning { background: #b58f50; }

.p-hero-card {
  position: relative;
  margin-top: 0;
  padding: clamp(20px, 2.4vw, 28px) clamp(22px, 2.8vw, 32px);
  border-radius: var(--piu-radius-panel);
  background: var(--piu-glass);
  border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  box-shadow: var(--piu-shadow);
  display: flex;
  flex-direction: column;
  justify-content: center;
}
#piulink-demo .p-hero-more {
  position: absolute;
  top: 16px;
  right: 16px;
  z-index: 2;
  width: 32px;
  height: 32px;
  min-height: 32px;
  border-radius: 50%;
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  color: var(--ink);
}
#piulink-demo .p-hero-more:hover {
  background: var(--piu-glass-hover);
}
.p-hero {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: clamp(14px, 2vw, 24px);
  min-height: 184px;
  padding: 2px 0;
}
.p-hero-text { position: relative; z-index: 1; min-width: 0; }
.p-hero-text h1 {
  font-size: clamp(24px, 2.7vw, 34px);
  font-weight: 600;
  letter-spacing: -.6px;
  margin-bottom: 6px;
  overflow-wrap: anywhere;
  line-height: 1.18;
}

.p-device-art {
  position: relative;
  display: grid;
  place-items: center;
  justify-self: center;
  width: clamp(140px, 16vw, 196px);
  max-width: 100%;
  height: clamp(106px, 12.2vw, 148px);
  flex: none;
}
.p-hero .p-device-art {
  margin-right: clamp(4px, 1vw, 14px);
}
.p-host-home-card {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 0;
  min-width: 0;
  padding: clamp(20px, 2.2vw, 26px) clamp(20px, 2.4vw, 26px);
  border-radius: var(--piu-radius-panel);
  background: var(--piu-glass);
  border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  box-shadow: var(--piu-shadow);
}
.p-host-home-head { margin-bottom: 10px; }
.p-host-home-head h2 { font-size: clamp(17px, 1.5vw, 19px); font-weight: 600; letter-spacing: -.2px; color: var(--ink); }
.p-host-sub { display: block; margin-top: 4px; font-size: 12.5px; color: var(--muted); line-height: 1.45; }
.p-host-toggle-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 0 12px;
}
.p-host-toggle-row strong { font-size: 14px; font-weight: 600; color: var(--ink); }
.p-invite-inline {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 6px 0 12px;
}
.p-qr-inline-frame {
  width: 140px;
  height: 140px;
  padding: 6px;
  border-radius: 14px;
  display: grid;
  place-items: center;
  background: #ffffff;
  border: 1px solid rgba(40, 83, 92, 0.14);
  box-shadow: 0 6px 16px rgba(24, 46, 56, 0.08);
}
.p-qr-inline-wait {
  width: 140px;
  height: 140px;
  padding: 12px;
  border-radius: 14px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  text-align: center;
  color: var(--muted);
  font-size: 11.5px;
  background: var(--piu-input-bg);
  border: 1px dashed var(--line);
}
.p-invite-inline-actions {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  width: 100%;
}
.p-invite-view-wrap {
  display: none;
  justify-content: center;
  padding: 2px 0 14px;
}
@media (max-width: 900px), (max-height: 659px) {
  .p-invite-inline { display: none; }
  .p-invite-view-wrap { display: flex; }
}
#piulink-demo .p-invite-view-pill {
  min-height: 36px;
  padding: 7px 24px;
  border-radius: 999px;
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  box-shadow: var(--piu-shadow-soft);
  color: var(--ink);
  font-size: 13px;
  font-weight: 500;
  display: inline-flex;
  align-items: center;
  gap: 7px;
}
#piulink-demo .p-invite-view-pill:hover {
  background: var(--piu-glass-hover);
  transform: translateY(-1px);
}
.p-host-footer-rows {
  display: flex;
  flex-direction: column;
  border-top: 1px solid var(--line);
  padding-top: 8px;
}
#piulink-demo .p-host-row-btn {
  display: flex;
  align-items: center;
  gap: 10px;
  width: calc(100% + 12px);
  margin-inline: -6px;
  min-height: 36px;
  padding: 8px 8px;
  border-radius: 10px;
  background: transparent;
  text-align: left;
  color: var(--ink);
  font-size: 13.5px;
  font-weight: 500;
}
#piulink-demo .p-host-row-btn:hover { background: var(--line); }
#piulink-demo .p-host-row-btn span { flex: 1; min-width: 0; }
#piulink-demo .p-host-row-btn svg:last-child { color: var(--muted); transition: transform .18s ease; }
#piulink-demo .p-host-row-btn:hover svg:last-child { transform: translateX(2px); }
.p-home-skill-hint {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-wrap: wrap;
  gap: 4px 10px;
  width: 100%;
  max-width: min(var(--piu-max-content, 1120px), 100%);
  margin-inline: auto;
  padding: 0 0 12px;
  background: transparent;
  border: none;
  font-size: 11.5px;
  line-height: 1.5;
  color: var(--muted);
  opacity: 0.72;
  text-align: center;
}
.p-home-skill-link {
  appearance: none;
  background: transparent;
  border: none;
  padding: 0;
  font: inherit;
  font-weight: 500;
  color: inherit;
  text-decoration: underline;
  text-underline-offset: 2px;
  cursor: pointer;
}
.p-home-skill-link:hover {
  opacity: 1;
  color: var(--ink);
}

/* D03 Invite Modal & QR */
.p-qr-modal-stage {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  padding: 2px 0 4px;
}
.p-qr-subtitle { font-size: 13.5px; font-weight: 600; color: var(--ink); text-align: center; }
.p-qr-caption { font-size: 12.5px; color: var(--muted); text-align: center; }
.p-qr-footer-note { font-size: 11.5px; color: var(--muted); text-align: center; margin-top: 2px; }
.p-qr-modal-frame {
  width: 196px; height: 196px; padding: 8px; border-radius: 16px;
  display: grid; place-items: center; margin-inline: auto;
  background: #ffffff; border: 1px solid rgba(40, 83, 92, 0.14);
  box-shadow: 0 8px 22px rgba(24, 46, 56, 0.10);
}
.p-qr-modal-wait {
  width: 196px; height: 196px; padding: 14px; border-radius: 16px;
  display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px;
  margin-inline: auto; text-align: center; color: var(--muted);
  background: var(--piu-input-bg); border: 1px dashed var(--line);
}
.p-host-link-input { width: 100%; padding: 9px 12px; font-size: 11.5px; text-align: left; color: var(--muted); }
.p-host-qr-actions { display: flex; flex-direction: column; gap: 8px; width: 100%; }
#piulink-demo .p-host-qr-actions .p-btn { width: 100%; min-height: 40px; padding: 9px 14px; font-size: 13.5px; white-space: nowrap; }
.p-host-qr-secondary-row { display: flex; align-items: center; justify-content: center; gap: 12px; width: 100%; }
#piulink-demo .p-host-qr-secondary-row .p-btn { width: auto; min-height: 34px; font-size: 12.5px; padding: 6px 12px; }
.p-host-status-grid {
  display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 6px;
  margin-bottom: 10px;
}
@media (max-width: 600px) { .p-host-status-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
.p-host-stat {
  padding: 6px 9px; border-radius: 10px;
  background: var(--piu-glass-soft); border: 1px solid var(--piu-glass-edge);
  min-width: 0;
  display: flex; align-items: baseline; justify-content: space-between; gap: 6px;
}
.p-host-stat small { display: block; font-size: 10.5px; color: var(--muted); white-space: nowrap; }
.p-host-stat strong {
  display: block; font-size: 11.5px; font-weight: 600; color: var(--ink);
  margin-top: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}

/* Monitor Artwork (Light + Dark) */
.p-display-object {
  position: relative;
  width: clamp(140px, 16vw, 196px);
  max-width: 100%;
  height: clamp(106px, 12.2vw, 148px);
}
.p-glass-screen {
  position: absolute;
  inset: 0 4px 24px;
  display: grid;
  place-items: center;
  border-radius: 12px;
  overflow: hidden;
  border: 4px solid #f7fbfc;
  background: linear-gradient(155deg, #e9f3f6 0%, #c6dce5 55%, #d6e7ee 100%);
  box-shadow: 0 0 0 1px rgba(48, 78, 90, 0.14), inset 0 1px 0 rgba(255, 255, 255, 0.85), 0 12px 26px rgba(32, 58, 68, 0.14);
  color: #3a596a9c;
}
.p-glass-screen::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: linear-gradient(135deg, rgba(255, 255, 255, 0.44) 0%, rgba(255, 255, 255, 0.10) 44%, transparent 45%);
  pointer-events: none;
}
.p-glass-neck {
  position: absolute; left: calc(50% - 12px); bottom: 7px; width: 24px; height: 21px;
  background: linear-gradient(180deg, #cfdce1 0%, #edf3f5 55%, #f8fbfc 100%);
  border-inline: 1px solid rgba(56, 86, 98, 0.12);
  border-radius: 0 0 6px 6px;
}
.p-glass-foot {
  position: absolute; left: calc(50% - 36px); bottom: 0; width: 72px; height: 10px;
  background: linear-gradient(180deg, #ffffff 0%, #dbe5e9 100%);
  border: 1px solid rgba(56, 86, 98, 0.12);
  border-radius: 999px;
  box-shadow: 0 6px 14px rgba(30, 56, 66, 0.20), 0 1px 2px rgba(30, 56, 66, 0.10);
}
#piulink-demo[data-piu-theme="dark"] .p-glass-screen,
#piulink-app[data-piu-theme="dark"] .p-glass-screen {
  border-color: rgba(142, 197, 208, 0.52);
  background: linear-gradient(155deg, rgba(168, 224, 236, 0.88) 0%, rgba(132, 196, 212, 0.72) 55%, rgba(112, 178, 196, 0.65) 100%);
  box-shadow: 0 0 32px rgba(142, 197, 208, 0.22), 0 0 0 1px rgba(255, 255, 255, 0.22), inset 0 1px 0 rgba(255, 255, 255, 0.45), 0 14px 28px rgba(0, 0, 0, 0.36);
  color: rgba(15, 34, 42, 0.68);
}
#piulink-demo[data-piu-theme="dark"] .p-glass-screen::after,
#piulink-app[data-piu-theme="dark"] .p-glass-screen::after {
  background: linear-gradient(135deg, rgba(255, 255, 255, 0.12) 0%, rgba(255, 255, 255, 0.03) 44%, transparent 45%);
}
#piulink-demo[data-piu-theme="dark"] .p-glass-neck,
#piulink-app[data-piu-theme="dark"] .p-glass-neck {
  background: linear-gradient(180deg, #5e737b 0%, #8398a0 55%, #6d8189 100%);
  border-inline-color: rgba(255, 255, 255, 0.14);
}
#piulink-demo[data-piu-theme="dark"] .p-glass-foot,
#piulink-app[data-piu-theme="dark"] .p-glass-foot {
  background: linear-gradient(180deg, #98acb4 0%, #61757d 100%);
  border-color: rgba(255, 255, 255, 0.18);
  box-shadow: 0 8px 18px rgba(0, 0, 0, 0.42);
}
@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] .p-glass-screen,
  #piulink-app[data-piu-theme="system"] .p-glass-screen {
    border-color: #7c929a;
    background: linear-gradient(155deg, #324c57 0%, #1c3039 58%, #253d47 100%);
    box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.14), inset 0 1px 0 rgba(255, 255, 255, 0.16), 0 14px 28px rgba(0, 0, 0, 0.36);
  }
  #piulink-demo[data-piu-theme="system"] .p-glass-screen::after,
  #piulink-app[data-piu-theme="system"] .p-glass-screen::after {
    background: linear-gradient(135deg, rgba(255, 255, 255, 0.12) 0%, rgba(255, 255, 255, 0.03) 44%, transparent 45%);
  }
  #piulink-demo[data-piu-theme="system"] .p-glass-neck,
  #piulink-app[data-piu-theme="system"] .p-glass-neck {
    background: linear-gradient(180deg, #5e737b 0%, #8398a0 55%, #6d8189 100%);
    border-inline-color: rgba(255, 255, 255, 0.14);
  }
  #piulink-demo[data-piu-theme="system"] .p-glass-foot,
  #piulink-app[data-piu-theme="system"] .p-glass-foot {
    background: linear-gradient(180deg, #98acb4 0%, #61757d 100%);
    border-color: rgba(255, 255, 255, 0.18);
    box-shadow: 0 8px 18px rgba(0, 0, 0, 0.42);
  }
}

.p-connect-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-top: 18px; }
#piulink-demo .p-connect-button.p-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 9px;
  min-width: 152px;
  min-height: 42px;
  padding: 9px 22px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-primary);
  color: var(--piu-on-primary);
  border: 1px solid rgba(255, 255, 255, 0.16);
  box-shadow: 0 8px 20px rgba(30, 62, 70, 0.20);
  font-size: 14px;
  font-weight: 600;
}
#piulink-demo .p-connect-button.p-btn:hover {
  background: var(--piu-primary-hover);
  color: var(--piu-on-primary);
  box-shadow: 0 10px 24px rgba(24, 52, 60, 0.26);
}
#piulink-demo .p-connect-button svg { transition: transform .18s ease; }
#piulink-demo .p-connect-button:hover svg:not(.p-spinner) { transform: translate(2px, -1px); }
.p-cancel { background: transparent; padding: 10px 12px; }
.p-progress {
  height: 3px;
  max-width: 280px;
  background: var(--line);
  border-radius: 3px;
  overflow: hidden;
  margin-top: 12px;
}
.p-progress:not(.is-active) { display: none; }
.p-progress > span {
  display: block; height: 100%; width: 100%;
  background: var(--piu-primary); border-radius: inherit;
  transform-origin: left; transition: transform .45s;
}
.p-mini-progress {
  height: 3px; background: var(--line); border-radius: 3px; overflow: hidden; margin-top: 8px;
}
.p-mini-progress > span {
  display: block; height: 100%; background: var(--piu-primary); border-radius: inherit; transition: width .35s;
}

.p-connect-status { margin: 8px 0 0; color: var(--muted); font-size: 13px; }
.p-devices-section { width: 100%; min-width: 0; }
.p-section-head { font-size: 13px; font-weight: 500; color: var(--muted); margin: 0 2px 12px; }
.p-device-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr));
  gap: clamp(12px, 1.6vw, 20px);
}
.p-device-grid.is-compact { gap: 10px; }
.p-device-card {
  display: flex;
  align-items: center;
  gap: 4px;
  border-radius: var(--piu-radius-tile);
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(14px) saturate(112%);
  backdrop-filter: blur(14px) saturate(112%);
  box-shadow: var(--piu-shadow-soft);
  transition: background .16s ease, border-color .16s ease, box-shadow .16s ease;
}
.p-device-card:hover {
  background: var(--piu-glass-hover);
  box-shadow: var(--piu-shadow);
}
.p-device-main {
  display: flex; align-items: center; gap: 13px; flex: 1; min-width: 0;
  text-align: left; background: transparent; border-radius: var(--piu-radius-tile); padding: 15px 18px; font-weight: 500;
}
.p-device-grid.is-compact .p-device-main { padding: 11px 14px; }
.p-device-chevron { color: var(--muted); transition: transform .18s ease; }
.p-device-card:hover .p-device-chevron { transform: translateX(2px); }
.p-device-group {
  margin-top: 16px; padding: 12px 18px 6px; border-radius: var(--piu-radius-tile);
  background: var(--piu-glass-soft); border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(14px) saturate(112%); backdrop-filter: blur(14px) saturate(112%);
}
.p-other-head { display: flex; justify-content: space-between; align-items: center; margin: 4px 4px 8px; color: var(--muted); font-size: 12px; }
.p-device-row { display: flex; align-items: center; gap: 12px; border-bottom: 1px solid var(--line); padding: 8px 0; }
.p-device-group .p-device-row:last-child { border-bottom: 0; }
.p-device-main.is-selected { background: var(--piu-glass); }
.p-device-group .p-device-main:hover, .p-ghost:hover, .p-icon-button:hover, .p-host-entry:hover { background: var(--line); }
.p-device-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-device-meta { display: flex; align-items: center; gap: 6px; color: var(--muted); white-space: nowrap; }

/* Bottom Footer & Skill Export CTA */
.p-footer-bar {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px 16px;
  width: 100%;
  max-width: min(var(--piu-max-content, 1120px), 100%);
  margin-inline: auto;
  margin-top: 0;
  padding: 12px 0 16px;
  border-top: 1px solid var(--line);
}
#piulink-demo .p-host-entry {
  display: inline-flex; align-items: center; justify-content: flex-start; gap: 8px;
  width: auto; margin-top: 0; padding: 8px 12px; border-radius: 11px;
  background: var(--piu-glass-soft); border: 1px solid var(--piu-btn-secondary-border);
  text-align: left; color: var(--ink);
}
#piulink-demo .p-host-entry:hover { background: var(--piu-glass-hover); color: var(--ink); }
.p-community-strip {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 7px;
  margin-left: auto;
}
#piulink-demo .p-community-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 32px;
  padding: 5px 11px;
  border-radius: 999px;
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-btn-secondary-border);
  color: var(--ink);
  font-size: 12px;
  font-weight: 500;
}
#piulink-demo .p-community-pill:hover {
  background: var(--piu-glass-hover);
  color: var(--ink);
  box-shadow: var(--piu-shadow-soft);
}
#piulink-demo .p-community-pill.is-accent {
  color: var(--accent);
  background: var(--piu-glass);
  border-color: var(--piu-glass-edge);
}
#piulink-demo .p-community-pill.p-skill-export-btn {
  background: var(--piu-primary);
  border-color: transparent;
  color: var(--piu-on-primary);
  font-weight: 600;
  padding: 5px 13px;
  box-shadow: var(--piu-shadow-soft);
}
#piulink-demo .p-community-pill.p-skill-export-btn:hover {
  background: var(--piu-primary-hover);
  color: var(--piu-on-primary);
  transform: translateY(-1px);
}

.p-empty {
  display: flex; flex-direction: column; align-items: center; justify-content: center;
  min-height: 290px; text-align: center; gap: 14px; padding: 26px 24px;
  border-radius: var(--piu-radius-panel);
  background: var(--piu-glass);
  border: 1px solid var(--piu-glass-edge);
  -webkit-backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  backdrop-filter: blur(var(--piu-blur)) saturate(118%);
  box-shadow: var(--piu-shadow);
}
.p-empty h1 { font-size: clamp(22px, 2.4vw, 26px); font-weight: 600; }

#piulink-demo .p-compact-pill {
  min-height: 34px;
  padding: 6px 16px;
  border-radius: var(--piu-radius-pill);
  font-size: 12.5px;
  font-weight: 600;
}
#piulink-demo .p-qr-refresh-btn {
  width: 34px;
  height: 34px;
  min-height: 34px;
  border-radius: 50%;
  background: var(--piu-surface-control);
  border: 1px solid var(--piu-edge-l1);
  color: var(--ink);
}
#piulink-demo .p-qr-refresh-btn:hover:not(:disabled) {
  background: var(--piu-btn-secondary-hover);
}
#piulink-demo .p-btn { display: inline-flex; align-items: center; justify-content: center; gap: 8px; min-height: 36px; border-radius: var(--piu-radius-control); padding: 8px 16px; white-space: nowrap; cursor: pointer; font-weight: 500; }
#piulink-demo .p-primary { background: var(--piu-primary); color: var(--piu-on-primary); }
#piulink-demo .p-primary:hover:not(:disabled) { background: var(--piu-primary-hover); color: var(--piu-on-primary); }
#piulink-demo .p-primary:disabled { background: var(--piu-disabled-bg); color: var(--piu-disabled-text); opacity: 1; }
#piulink-demo .p-secondary { background: var(--piu-btn-secondary-bg); border: 1px solid var(--piu-btn-secondary-border); color: var(--ink); }
#piulink-demo .p-secondary:hover:not(:disabled) { background: var(--piu-btn-secondary-hover); }
#piulink-demo .p-ghost { background: transparent; color: var(--ink); }
#piulink-demo .p-ghost:hover:not(:disabled) { background: var(--piu-btn-secondary-bg); }
.p-icon-button { display: inline-flex; align-items: center; justify-content: center; width: 36px; height: 36px; flex: none; background: transparent; color: var(--ink); }
#p-feature-menu {
  background: var(--piu-glass-soft); border: 1px solid var(--piu-btn-secondary-border); border-radius: 50%;
  -webkit-backdrop-filter: blur(12px); backdrop-filter: blur(12px);
}
.p-text-button { display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px; background: var(--piu-btn-secondary-bg); border: 1px solid var(--piu-btn-secondary-border); border-radius: 8px; color: var(--ink); font-weight: 600; }
.p-text-button:hover:not(:disabled) { background: var(--piu-btn-secondary-hover); }
#piulink-demo .p-danger { background: var(--piu-error-bg); border: 1px solid var(--piu-error-border); color: var(--piu-error); }
#piulink-demo .p-danger:hover { filter: brightness(0.96); }
.p-wide { width: 100%; margin-top: 15px; }

.p-field {
  display: block; width: 100%; padding: 10px 12px;
  border: 1px solid var(--piu-input-border); border-radius: var(--piu-radius-control);
  background: var(--piu-input-bg); color: var(--ink); user-select: text;
}
.p-field::placeholder { color: var(--muted); opacity: 0.72; }
.p-form-field { display: block; margin: 13px 0 6px; font-size: 13px; font-weight: 500; }
.p-form-error { color: var(--piu-error); margin-top: 8px; font-size: 12px; }
.p-note { color: var(--muted); font-size: 12px; line-height: 1.65; margin-top: 10px; }
.p-divider-label { display: flex; align-items: center; gap: 12px; margin: 18px 0 10px; color: var(--muted); font-size: 11.5px; }
.p-divider-label::before, .p-divider-label::after { content: ""; height: 1px; flex: 1; background: var(--line); }

/* D02 Segmented Toggle & Multiline Invite Paste Box */
.p-segmented {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 4px;
  padding: 4px;
  border-radius: var(--piu-radius-control);
  background: var(--line);
  border: 1px solid var(--piu-glass-edge);
  margin: 10px 0 14px;
}
#piulink-demo .p-seg-btn {
  min-height: 32px;
  padding: 6px 12px;
  border-radius: 9px;
  background: transparent;
  color: var(--muted);
  font-size: 13px;
  font-weight: 500;
}
#piulink-demo .p-seg-btn.is-active {
  background: var(--piu-surface-elevated);
  color: var(--ink);
  font-weight: 600;
  box-shadow: var(--piu-shadow-soft);
}
.p-invite-box {
  position: relative;
  display: flex;
  flex-direction: column;
}
.p-invite-textarea {
  min-height: 92px;
  resize: vertical;
  padding-right: 42px;
  line-height: 1.5;
}
#piulink-demo .p-invite-paste-btn {
  position: absolute;
  top: 8px;
  right: 8px;
  width: 32px;
  height: 32px;
  min-height: 32px;
  border-radius: 9px;
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  color: var(--muted);
}
#piulink-demo .p-invite-paste-btn:hover { background: var(--piu-glass-hover); color: var(--ink); }
#piulink-demo .p-advanced-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 30px;
  padding: 4px 6px;
  margin-top: 8px;
  background: transparent;
  color: var(--muted);
  font-size: 12.5px;
  font-weight: 500;
}
#piulink-demo .p-advanced-toggle:hover { color: var(--ink); background: var(--line); }

/* D08 Theme Preview Grid */
.p-theme-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
  margin-top: 8px;
}
@media (max-width: 540px) {
  .p-theme-grid { grid-template-columns: 1fr; }
}
#piulink-demo .p-theme-card {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 10px;
  border-radius: 16px;
  background: var(--piu-glass-soft);
  border: 1.5px solid var(--piu-glass-edge);
  text-align: center;
}
#piulink-demo .p-theme-card:hover { background: var(--piu-glass-hover); }
#piulink-demo .p-theme-card.is-active {
  border-color: var(--piu-primary);
  box-shadow: 0 0 0 1px var(--piu-primary);
}
.p-theme-thumb {
  position: relative;
  width: 100%;
  aspect-ratio: 16 / 10;
  border-radius: 10px;
  overflow: hidden;
  border: 1px solid rgba(120, 145, 154, 0.25);
  display: grid;
  grid-template-columns: 1.45fr 1fr;
  gap: 6px;
  padding: 8px;
}
.p-theme-thumb.is-light { background: linear-gradient(135deg, #c6d7dc, #eef2f0); }
.p-theme-thumb.is-dark { background: linear-gradient(135deg, #162930, #1e3138); }
.p-theme-thumb.is-system {
  background: linear-gradient(110deg, #dce6e8 0%, #eef2f0 50%, #162930 50.2%, #1d3138 100%);
}
.p-theme-mini-card {
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.72);
  border: 1px solid rgba(255, 255, 255, 0.85);
}
.p-theme-thumb.is-dark .p-theme-mini-card {
  background: rgba(44, 66, 76, 0.80);
  border-color: rgba(255, 255, 255, 0.14);
}
.p-theme-thumb.is-system .p-theme-mini-card:last-child {
  background: rgba(34, 52, 60, 0.84);
  border-color: rgba(255, 255, 255, 0.16);
}
.p-theme-check {
  position: absolute;
  top: 6px;
  right: 6px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: var(--piu-primary);
  color: var(--piu-on-primary);
  font-size: 11px;
  font-weight: 700;
  box-shadow: 0 2px 6px rgba(0, 0, 0, 0.20);
}
.p-theme-label { font-size: 13px; font-weight: 500; color: var(--ink); }

#p-overlay {
  position: absolute;
  inset: 0;
  z-index: 30;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: clamp(14px, 3vw, 24px);
  background: rgba(18, 32, 40, 0.24);
  -webkit-backdrop-filter: blur(20px) saturate(120%);
  backdrop-filter: blur(20px) saturate(120%);
  animation: pl-modal-backdrop-in var(--pl-dur-modal, 220ms) var(--pl-ease-out-expo, cubic-bezier(0.16, 1, 0.3, 1)) both;
}
#p-window.is-heavy-modal #p-overlay {
  background: rgba(14, 26, 32, 0.44);
  -webkit-backdrop-filter: blur(42px) saturate(135%);
  backdrop-filter: blur(42px) saturate(135%);
}
#p-modal {
  width: min(520px, 100%);
  max-height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  border: 1px solid var(--piu-glass-edge);
  border-radius: var(--piu-radius-panel);
  background: var(--piu-surface-elevated);
  -webkit-backdrop-filter: blur(48px) saturate(140%);
  backdrop-filter: blur(48px) saturate(140%);
  box-shadow: 0 28px 72px rgba(10, 22, 28, 0.30);
  animation: pl-modal-card-in var(--pl-dur-modal, 220ms) var(--pl-ease-spring, cubic-bezier(0.22, 1, 0.36, 1)) both;
}
#p-modal.p-modal-wide { width: min(760px, 100%); height: min(700px, calc(100vh - 48px)); }
#p-modal.p-modal-qr { width: min(380px, 100%); }
#p-modal-content { display: flex; flex-direction: column; min-height: 0; height: 100%; max-height: 100%; }
.p-modal-head { display: flex; align-items: center; justify-content: space-between; gap: 15px; padding: 20px 24px 10px; flex: none; }
.p-modal-head h2 { font-size: 18px; font-weight: 600; line-height: 1.3; }
.p-modal-body { padding: 8px 24px 20px; overflow: auto; flex: 1; min-height: 0; scrollbar-width: thin; }
.p-modal-body > p { margin-bottom: 10px; }
.p-modal-group {
  padding: 14px 16px;
  border-radius: var(--piu-radius-tile);
  background: var(--piu-glass-soft);
  border: 1px solid var(--piu-glass-edge);
  margin-bottom: 12px;
}
.p-modal-group:last-child { margin-bottom: 0; }
.p-host-bento-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(360px, 1fr));
  gap: 14px;
  align-items: start;
  width: 100%;
  min-width: 0;
}
.p-host-bento-grid > .p-modal-group {
  margin-bottom: 0;
  min-width: 0;
  background: var(--piu-glass-l1);
  border: 1px solid var(--piu-edge-l1);
  border-radius: var(--piu-radius-modal);
  box-shadow: inset 1px 1px 0 var(--piu-edge-l1), var(--piu-shadow-soft);
  overflow: hidden;
}
.p-host-bento-grid > .p-bento-span-2 {
  grid-column: 1 / -1;
}
.p-host-scroll-list {
  max-height: 280px;
  overflow-y: auto;
  scrollbar-width: thin;
  padding-right: 4px;
}
@media (max-width: 780px) {
  .p-host-bento-grid {
    grid-template-columns: 1fr;
  }
}
.p-modal-group-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
  letter-spacing: 0.2px;
  margin-bottom: 6px;
}
.p-about-hero {
  display: flex; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap;
}
.p-about-id { display: flex; align-items: center; gap: 12px; min-width: 0; }
.p-about-mark {
  display: grid; place-items: center; width: 44px; height: 44px; border-radius: 14px;
  background: var(--piu-glass); border: 1px solid var(--piu-glass-edge);
  color: var(--accent); flex: none;
}
.p-about-meta h3 { font-size: 15.5px; font-weight: 600; margin-bottom: 2px; }
.p-about-meta p { color: var(--muted); font-size: 12px; }
.p-social-grid {
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px; margin-top: 6px;
}
#piulink-demo .p-social-card {
  display: flex; align-items: center; gap: 10px; width: 100%; padding: 10px 12px; border-radius: var(--piu-radius-control);
  background: var(--piu-glass-soft); border: 1px solid var(--piu-glass-edge); text-align: left;
}
#piulink-demo .p-social-card:hover { background: var(--piu-glass-hover); box-shadow: var(--piu-shadow-soft); }
.p-social-card-icon {
  display: grid; place-items: center; width: 30px; height: 30px; border-radius: 9px;
  background: var(--line); color: var(--accent); flex: none;
}
.p-social-card-body { flex: 1; min-width: 0; }
.p-social-card-body strong { display: block; font-size: 12.5px; font-weight: 600; }
.p-social-card-body small { display: block; color: var(--muted); font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-modal-foot { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: 10px; padding: 14px 24px; border-top: 1px solid var(--line); background: transparent; flex: none; }

#p-context {
  position: absolute;
  z-index: 40;
  min-width: 215px;
  padding: 6px;
  border: 1px solid var(--piu-glass-edge);
  border-radius: var(--piu-radius-menu);
  background: var(--piu-surface-elevated);
  -webkit-backdrop-filter: blur(23px) saturate(110%);
  backdrop-filter: blur(23px) saturate(110%);
  box-shadow: var(--piu-shadow);
  animation: pl-popover-in var(--pl-dur-micro, 140ms) var(--pl-ease-spring, cubic-bezier(0.22, 1, 0.36, 1)) both;
}
.p-menu-item { display: flex; align-items: center; gap: 10px; width: 100%; padding: 9px 11px; text-align: left; background: transparent; }
.p-menu-item:hover, .p-list-item:hover { background: var(--line); }
.p-menu-divider { height: 1px; background: var(--line); margin: 4px 0; }
.p-list-item { display: flex; align-items: center; gap: 11px; width: 100%; padding: 12px 10px; border-bottom: 1px solid var(--line); background: transparent; text-align: left; border-radius: 10px; }
.p-list-item:last-child { border-bottom: 0; }
.p-list-item > span { flex: 1; min-width: 0; }
.p-list-item small { display: block; color: var(--muted); margin-top: 2px; }

.p-app-toolbar { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 14px; }
.p-app-toolbar .p-field { flex: 1; min-width: 180px; }
.p-app-toolbar .p-tabs { margin-bottom: 0; }
.p-app-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 10px; }
.p-app-tile {
  position: relative; display: flex; align-items: center; gap: 10px;
  padding: 10px 10px 10px 12px; border-radius: 16px;
  background: var(--piu-glass-soft); border: 1px solid var(--piu-glass-edge);
  box-shadow: var(--piu-shadow-soft);
  transition: transform .14s, background .16s, box-shadow .18s;
}
.p-app-tile:hover { background: var(--piu-glass-hover); box-shadow: var(--piu-shadow); transform: translateY(-1px); }
.p-app-launch { display: flex; align-items: center; gap: 11px; flex: 1; min-width: 0; background: transparent; text-align: left; padding: 2px 0; border-radius: 10px; }
.p-app-badge {
  width: 38px; height: 38px; border-radius: 11px; flex: none;
  display: grid; place-items: center; font-weight: 680; font-size: 14px;
  background: var(--line); color: var(--accent); border: 1px solid var(--piu-glass-edge);
}
.p-app-badge.is-desktop { background: rgba(63, 138, 104, 0.16); color: #2b6b4f; }
.p-app-badge.is-game { background: rgba(78, 99, 140, 0.16); color: #3c517a; }
.p-app-badge.is-tool { background: rgba(140, 98, 34, 0.14); color: #7c561d; }
#piulink-demo[data-piu-theme="dark"] .p-app-badge.is-desktop,
#piulink-app[data-piu-theme="dark"] .p-app-badge.is-desktop { color: #8ad1ae; }
#piulink-demo[data-piu-theme="dark"] .p-app-badge.is-game,
#piulink-app[data-piu-theme="dark"] .p-app-badge.is-game { color: #a7beed; }
#piulink-demo[data-piu-theme="dark"] .p-app-badge.is-tool,
#piulink-app[data-piu-theme="dark"] .p-app-badge.is-tool { color: #dfbe84; }
@media (prefers-color-scheme: dark) {
  #piulink-demo[data-piu-theme="system"] .p-app-badge.is-desktop,
  #piulink-app[data-piu-theme="system"] .p-app-badge.is-desktop { color: #8ad1ae; }
  #piulink-demo[data-piu-theme="system"] .p-app-badge.is-game,
  #piulink-app[data-piu-theme="system"] .p-app-badge.is-game { color: #a7beed; }
  #piulink-demo[data-piu-theme="system"] .p-app-badge.is-tool,
  #piulink-app[data-piu-theme="system"] .p-app-badge.is-tool { color: #dfbe84; }
}
.p-app-info { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.p-app-info strong { display: block; font-size: 13.5px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-app-info small { display: block; font-size: 11.5px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-app-actions { display: flex; align-items: center; gap: 2px; flex: none; }
.p-app-arrow { color: var(--muted); opacity: 0.65; }
.p-app-tile:hover .p-app-arrow { color: var(--accent); opacity: 1; }
.p-star-btn.is-fav { color: #c2882b; }

.p-scope-switch {
  display: inline-flex; align-items: center; gap: 4px; padding: 4px; border-radius: 999px;
  background: var(--line); border: 1px solid var(--piu-glass-edge); margin-bottom: 12px;
}
#piulink-demo .p-scope-btn {
  min-height: 30px; padding: 5px 15px; border-radius: 999px; background: transparent;
  color: var(--muted); font-size: 12.5px; font-weight: 600;
}
#piulink-demo .p-scope-btn.is-active {
  background: var(--piu-surface-elevated); color: var(--ink); box-shadow: var(--piu-shadow-soft);
}
.p-port-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-top: 8px; }
.p-port-row .p-field { width: 126px; padding: 7px 10px; }

.p-tabs { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-bottom: 12px; }
#piulink-demo .p-tab {
  padding: 6px 12px; min-height: 30px; border-radius: 999px;
  background: var(--piu-btn-secondary-bg); border: 1px solid var(--piu-btn-secondary-border); color: var(--ink); font-size: 12px; font-weight: 500;
}
#piulink-demo .p-tab:hover { background: var(--piu-btn-secondary-hover); color: var(--ink); }
#piulink-demo .p-tab.is-active { background: var(--piu-primary); border-color: var(--piu-primary); color: var(--piu-on-primary); font-weight: 600; }

.p-badge {
  display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px;
  background: var(--line); color: var(--accent); font-size: 11px; font-weight: 600;
}
.p-badge.p-badge-warn { background: #b58f5024; color: #b58f50; }

.p-setting-row { display: flex; align-items: center; justify-content: space-between; gap: 15px; padding: 11px 0; border-bottom: 1px solid var(--line); }
.p-setting-row:last-child { border-bottom: 0; }
.p-setting-row small { display: block; margin-top: 2px; color: var(--muted); }
.p-setting-row select { width: auto; max-width: 58%; background: var(--piu-input-bg); border: 1px solid var(--piu-input-border); border-radius: 10px; padding: 7px 11px; color: var(--ink); }
.p-switch { appearance: none; display: inline-block; flex: none; width: 42px; height: 24px; border-radius: 999px; background: rgba(124, 146, 152, 0.36); position: relative; cursor: pointer; border: 0; transition: background .16s ease; }
.p-switch::after { content: ""; position: absolute; top: 3px; left: 3px; width: 18px; height: 18px; border-radius: 50%; background: white; box-shadow: 0 1px 3px rgba(0, 0, 0, 0.24); transition: transform .18s; }
.p-switch:checked { background: var(--piu-primary); }
.p-switch:checked::after { transform: translateX(18px); }
.p-range { width: 100%; accent-color: var(--piu-primary); }

.p-banner { display: flex; align-items: center; gap: 9px; padding: 12px; background: var(--piu-glass-soft); border-radius: 12px; margin: 10px 0; flex-wrap: wrap; }
.p-banner small { margin-left: auto; color: var(--muted); }
.p-banner.p-error { background: var(--piu-error-bg); color: var(--piu-error); }
.p-inline-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 12px; }
.p-discovery { display: grid; justify-items: center; gap: 10px; padding: 24px 12px; text-align: center; }
.p-scan { display: grid; place-items: center; width: 70px; height: 70px; border-radius: 22px; background: var(--piu-glass-soft); color: var(--accent); }
.p-empty-state { display: grid; justify-items: center; gap: 10px; padding: 22px 12px; text-align: center; }

.p-qr-box {
  display: flex; flex-direction: column; align-items: center; gap: 10px;
  padding: 18px; background: #ffffff; color: #24343a; border-radius: 16px; border: 1px solid rgba(40, 83, 92, 0.14);
  margin: 12px 0;
}

.p-terminal {
  overflow: hidden; background: var(--piu-glass-soft); color: var(--ink);
  border: 1px solid var(--piu-glass-edge); border-radius: 14px;
}
.p-terminal-top {
  display: flex; align-items: center; justify-content: space-between;
  padding: 10px 14px; background: var(--piu-glass); color: var(--ink);
  font-weight: 600; border-bottom: 1px solid var(--line);
}
.p-terminal-top small { padding: 2px 8px; border-radius: 999px; background: var(--line); color: var(--accent); font-weight: 600; }
.p-terminal-log {
  min-height: 170px; max-height: 240px; overflow: auto; white-space: pre-wrap; word-break: break-all;
  padding: 14px; font: 12px/1.65 ui-monospace, SFMono-Regular, Consolas, monospace;
  color: var(--ink); margin: 0; user-select: text;
}
.p-terminal-form {
  display: flex; align-items: center; gap: 8px; padding: 8px 12px;
  background: var(--piu-glass); border-top: 1px solid var(--line);
}
.p-terminal-form label { color: var(--accent); font-weight: 600; font-family: ui-monospace, SFMono-Regular, Consolas, monospace; }
.p-terminal-form input {
  min-width: 0; flex: 1; background: transparent; border: 0; color: var(--ink);
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace; outline: none; user-select: text;
}

.p-log-box {
  min-height: 110px; max-height: 220px; overflow: auto; white-space: pre-wrap; word-break: break-all;
  padding: 12px; border-radius: 12px; background: var(--piu-input-bg); border: 1px solid var(--piu-input-border);
  font: 11.5px/1.6 ui-monospace, SFMono-Regular, Consolas, monospace; color: var(--ink);
  user-select: text; margin: 8px 0;
}

.p-grid-2 { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }

.p-transfer-list { max-height: 240px; overflow: auto; }
.p-queue-item { display: flex; align-items: center; gap: 11px; padding: 11px 0; border-bottom: 1px solid var(--line); }
.p-queue-body { flex: 1; min-width: 0; }
.p-queue-body strong { display: block; font-size: 12.5px; overflow-wrap: anywhere; }
.p-queue-body small { display: block; color: var(--muted); margin-top: 3px; }

#p-toast {
  position: absolute;
  z-index: 60;
  top: 62px;
  left: 50%;
  transform: translate(-50%, 0);
  max-width: calc(100% - 32px);
  min-height: 34px;
  display: inline-flex;
  align-items: center;
  padding: 6px 16px;
  border-radius: var(--piu-radius-pill);
  background: var(--piu-glass-l4);
  border: 1px solid var(--piu-edge-l4);
  -webkit-backdrop-filter: blur(var(--piu-blur-l4));
  backdrop-filter: blur(var(--piu-blur-l4));
  color: #F1F5F9;
  font-size: 12.5px;
  font-weight: 500;
  pointer-events: none;
  box-shadow: var(--piu-shadow-l4);
  animation: pl-toast-in var(--pl-dur-modal, 220ms) var(--pl-ease-spring, cubic-bezier(0.22, 1, 0.36, 1)) both;
}

.p-connecting .p-device-art { opacity: .65; }
.p-spinner { animation: p-matte-spin .85s linear infinite; }

/* Solid & reduced motion overrides (CSS variable driven across light, dark, and system-dark) */
#piulink-demo.p-solid #p-window::before { background: var(--piu-solid-window); -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid #p-overlay { background: var(--piu-solid-overlay); -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid #p-window.is-modal-open #p-home { filter: none; opacity: 0.55; transform: none; pointer-events: none; }
#piulink-demo.p-solid .p-hero-card,
#piulink-demo.p-solid .p-host-home-card,
#piulink-demo.p-solid .p-empty,
#piulink-demo.p-solid .p-device-card,
#piulink-demo.p-solid .p-device-group,
#piulink-demo.p-solid .p-modal-group,
#piulink-demo.p-solid .p-about-card,
#piulink-demo.p-solid .p-social-pill,
#piulink-demo.p-solid .p-more-pill,
#piulink-demo.p-solid .p-banner { background: var(--piu-solid-card); -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid .p-banner.p-error { background: var(--piu-error-bg); color: var(--piu-error); }
#piulink-demo.p-solid #p-modal, #piulink-demo.p-solid #p-context, #piulink-demo.p-solid .p-settings-popover {
  background: var(--piu-solid-modal); -webkit-backdrop-filter: none; backdrop-filter: none;
}

/* Plan B Mist-Teal In-Stream Cockpit: 4-Column Quick Dock, Grouped Bento Cards, Rose-Coral Exit Pill */
.p-stream-quick-dock {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
  margin-bottom: 12px;
}
#piulink-demo .p-stream-quick-tile {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
  min-height: 54px;
  padding: 6px 4px;
  border-radius: 14px;
  background: rgba(28, 42, 51, 0.84);
  border: 1px solid rgba(255, 255, 255, 0.14);
  color: #F1F5F9;
  font-size: 11.5px;
  font-weight: 550;
}
#piulink-demo .p-stream-quick-tile:hover {
  background: rgba(36, 54, 66, 0.92);
  border-color: rgba(142, 197, 208, 0.36);
}
#piulink-demo .p-stream-quick-tile.is-active {
  background: rgba(142, 197, 208, 0.18);
  border-color: rgba(142, 197, 208, 0.56);
  color: #8EC5D0;
  box-shadow: 0 0 18px rgba(142, 197, 208, 0.16);
}
.p-stream-bento-card {
  border-radius: 16px;
  background: rgba(22, 34, 43, 0.78);
  border: 1px solid rgba(255, 255, 255, 0.14);
  overflow: hidden;
  margin-bottom: 10px;
}
.p-stream-bento-head {
  padding: 10px 14px 6px;
  font-size: 11.5px;
  font-weight: 650;
  letter-spacing: 0.04em;
  color: #8EC5D0;
  border-bottom: 1px solid rgba(255, 255, 255, 0.094);
}
.p-stream-bento-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 14px;
  border-bottom: 1px solid rgba(255, 255, 255, 0.094);
  color: #F1F5F9;
}
.p-stream-bento-row:last-child { border-bottom: 0; }
#piulink-demo .p-stream-exit-pill {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  width: 100%;
  min-height: 44px;
  padding: 0 16px;
  border-radius: 999px;
  background: rgba(248, 113, 113, 0.15);
  border: 1px solid rgba(248, 113, 113, 0.32);
  color: #FCA5A5;
  font-size: 13px;
  font-weight: 600;
}
#piulink-demo .p-stream-exit-pill:hover {
  background: rgba(248, 113, 113, 0.24);
  border-color: rgba(248, 113, 113, 0.48);
  color: #F87171;
}

@keyframes p-matte-spin { to { transform: rotate(360deg); } }
"#;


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

/// Plan B IDE Glass CSS custom property names.
pub const PLAN_B_CSS_TOKENS: &[&str] = &[
    "--piu-glass-l0",
    "--piu-glass-l1",
    "--piu-glass-l2",
    "--piu-glass-l3",
    "--piu-glass-l4",
    "--piu-blur-l1",
    "--piu-blur-l2",
    "--piu-blur-l3",
    "--piu-blur-l4",
    "--piu-edge-l1",
    "--piu-edge-l2",
    "--piu-edge-l3",
    "--piu-edge-l4",
    "--piu-shadow-l1",
    "--piu-shadow-l2",
    "--piu-shadow-l3",
    "--piu-shadow-l4",
    "--piu-accent-glacier",
    "--piu-on-glacier",
    "--piu-surface-control",
    "--piu-border-hairline",
    "--piu-text-primary",
    "--piu-text-secondary",
    "--piu-ok",
    "--piu-ok-bg",
    "--piu-warn",
    "--piu-warn-bg",
    "--piu-danger",
    "--piu-danger-bg",
    "--piu-radius-modal",
    "--piu-radius-drawer",
    "--piu-radius-popover",
    "--piu-radius-pill",
];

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

/// Core Matte Glass CSS custom property names shared across platforms.
pub const REQUIRED_CSS_TOKENS: &[&str] = &[
    "--piu-bg",
    "--piu-bg-cool",
    "--piu-bg-warm",
    "--ink",
    "--muted",
    "--line",
    "--accent",
    "--piu-primary",
    "--piu-primary-hover",
    "--piu-on-primary",
    "--piu-glass",
    "--piu-glass-soft",
    "--piu-glass-hover",
    "--piu-glass-edge",
    "--piu-surface-elevated",
    "--piu-input-bg",
    "--piu-input-border",
    "--piu-radius-panel",
    "--piu-radius-tile",
    "--piu-radius-control",
    "--piu-radius-menu",
    "--piu-blur",
];

#[cfg(test)]
mod tests {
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
}
