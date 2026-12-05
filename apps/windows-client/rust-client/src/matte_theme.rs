/// PiuLink Matte Glass (雾面玻璃) design system CSS for Windows Desktop Dioxus UI.
pub const PIULINK_THEME_CSS: &str = r#"
html, body, #main {
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  background: #b8c8ca;
  color: #24323a;
  font-family: Inter, "Segoe UI", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased;
  overflow: hidden;
  user-select: none;
}

#piulink-demo {
  --ink: #24323a;
  --muted: #52646c;
  --line: #324e581c;
  --accent: #3d5964;
  position: relative;
  isolation: isolate;
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  color: var(--ink);
  font: 13px/1.5 Inter, "Segoe UI", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif;
  color-scheme: light;
  outline: none;
}

#piulink-demo *, #piulink-demo *::before, #piulink-demo *::after {
  box-sizing: border-box;
}

#piulink-demo [hidden] { display: none !important; }
#piulink-demo button, #piulink-demo input, #piulink-demo select, #piulink-demo textarea { font: inherit; }
:where(#piulink-demo button) {
  min-height: 34px;
  border-radius: 10px;
  border: 0;
  touch-action: manipulation;
  -webkit-tap-highlight-color: transparent;
  cursor: pointer;
  color: inherit;
  transition: background .16s, transform .16s, box-shadow .18s;
}
#piulink-demo button:disabled { cursor: not-allowed; opacity: .72; }
#piulink-demo button:active:not(:disabled) { transform: scale(.98); }
#piulink-demo svg { stroke-width: 1.7; flex: none; vertical-align: middle; }
#piulink-demo h1, #piulink-demo h2, #piulink-demo h3, #piulink-demo p { margin: 0; }
#piulink-demo h3 { font-size: 15px; }
#piulink-demo small { font-size: 11px; }

#p-stage {
  position: relative;
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background: #b8c8ca;
  isolation: isolate;
}

.p-wallpaper {
  position: absolute;
  inset: -7%;
  overflow: hidden;
  pointer-events: none;
  background: linear-gradient(130deg, #c5d4d8 0%, #ecebe4 48%, #a7b9bd 100%);
  transform: translate(0, 0) scale(1.04);
  transition: transform 1.7s cubic-bezier(.22, .65, .25, 1);
}
.p-wallpaper-fold { position: absolute; }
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
  background: linear-gradient(120deg, #c1b5a7 0%, #e4dcd0 48%, #f4eee6 95%);
  box-shadow: 0 -15px 40px #69766f10, inset 0 2px 0 #ffffff5c;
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
  transition: opacity .22s, transform .22s;
}
#p-window::before {
  content: "";
  position: absolute;
  inset: 0;
  z-index: -1;
  border-radius: inherit;
  pointer-events: none;
  background: linear-gradient(135deg, #ffffff8c 0%, #f7faf877 43%, #eef5f46b 100%);
  -webkit-backdrop-filter: blur(23px) saturate(112%);
  backdrop-filter: blur(23px) saturate(112%);
}
#p-window::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 70;
  border-radius: inherit;
  pointer-events: none;
  box-shadow: inset 1px 1px 0 #ffffffb0, inset -1px -1px 0 #ffffff36;
}

#p-titlebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex: none;
  height: 52px;
  padding-left: 24px;
  background: linear-gradient(90deg, #ffffff24, #ffffff09);
  border-bottom: 1px solid #ffffff38;
  cursor: default;
}
.p-brand-wrap { display: flex; align-items: center; gap: 10px; min-width: 0; }
.p-brand { display: flex; align-items: center; gap: 9px; font-weight: 600; }
#piulink-demo .p-brand-btn {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  min-height: 34px;
  padding: 4px 10px 4px 5px;
  border-radius: 11px;
  background: transparent;
  font-weight: 600;
}
#piulink-demo .p-brand-btn:hover {
  background: rgba(255, 255, 255, 0.48);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.78);
}
.p-brand-tag {
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.42);
  border: 1px solid rgba(255, 255, 255, 0.65);
  color: var(--muted);
  font-size: 11px;
  font-weight: 500;
}
.p-brand-icon {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: 9px;
  background: #ffffff4a;
  border: 1px solid #ffffff66;
  box-shadow: inset 0 1px 0 #ffffff80;
  color: #24323a;
}
.p-window-controls { display: flex; align-items: center; height: 100%; gap: 0; }
.p-window-controls .p-icon-button { width: 44px; height: 100%; border-radius: 0; }
.p-window-controls button:last-child:hover { background: #ae5550; color: white; }

#p-home {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  padding: 14px clamp(20px, 4vw, 46px) 0;
  transition: filter .22s ease, opacity .22s ease, transform .24s cubic-bezier(.22, 1, .36, 1);
}
#piulink-demo:not(.p-solid) #p-window.is-modal-open #p-home {
  filter: blur(22px) saturate(1.06);
  opacity: 0.35;
  transform: scale(0.988);
  pointer-events: none;
}
#piulink-demo:not(.p-solid) #p-window.is-heavy-modal #p-home {
  filter: blur(30px) saturate(1.08);
  opacity: 0.25;
  transform: scale(0.984);
}
.p-homebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex: none;
}
.p-homebar > div { display: flex; align-items: center; gap: 8px; }
.p-homebar [data-act="new"] { background: #ffffff30; border: 1px solid #ffffff50; }
.p-homebar [data-act="settings"] { background: #ffffff24; border: 1px solid #ffffff40; border-radius: 50%; }
.p-settings-split { position: relative; display: inline-flex; align-items: center; padding-bottom: 6px; margin-bottom: -6px; }
#piulink-demo .p-settings-trigger {
  display: inline-flex; align-items: center; gap: 6px;
  min-height: 36px; padding: 6px 12px; border-radius: 999px;
  background: rgba(255, 255, 255, 0.34); border: 1px solid rgba(255, 255, 255, 0.62);
  font-size: 13px; font-weight: 500;
}
#piulink-demo .p-settings-trigger:hover { background: rgba(255, 255, 255, 0.62); }
.p-settings-popover {
  position: absolute; right: 0; top: 100%; z-index: 45;
  width: 248px; padding: 7px; border-radius: 16px;
  background: linear-gradient(155deg, rgba(255, 255, 255, 0.94), rgba(240, 247, 246, 0.90));
  border: 1px solid rgba(255, 255, 255, 0.96);
  -webkit-backdrop-filter: blur(28px) saturate(135%);
  backdrop-filter: blur(28px) saturate(135%);
  box-shadow: inset 0 1px 0 #ffffff, 0 16px 38px rgba(18, 36, 44, 0.18);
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
  padding: 9px 11px; border-radius: 11px; background: transparent; text-align: left;
}
#piulink-demo .p-settings-pop-item:hover { background: rgba(61, 89, 100, 0.10); }
.p-settings-pop-item span { flex: 1; min-width: 0; }
.p-settings-pop-item strong { display: block; font-size: 13px; font-weight: 600; }
.p-settings-pop-item small { display: block; font-size: 11px; color: var(--muted); }

.p-home-split {
  display: grid;
  grid-template-columns: minmax(0, 1.06fr) minmax(0, 0.94fr);
  gap: 20px;
  align-items: stretch;
  margin: auto 0;
}
.p-home-left { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
.p-home-left > .p-empty { flex: 1; min-height: 368px; padding: 30px 28px; gap: 12px; }
.p-home-right { display: flex; flex-direction: column; min-width: 0; }
@media (max-width: 820px) {
  .p-home-split { grid-template-columns: 1fr; }
}
#p-home-content {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  flex-direction: column;
  padding: 14px 0 18px;
  scrollbar-width: thin;
  scrollbar-color: #6d858a55 transparent;
}

.p-eyebrow { display: flex; align-items: center; gap: 7px; color: var(--muted); margin-bottom: 10px; }
.p-status { display: inline-flex; align-items: center; gap: 6px; color: #42735d; }
.p-status.offline { color: var(--muted); }
.p-dot { display: inline-block; flex: none; width: 6px; height: 6px; border-radius: 50%; background: #9ba5a8; }
.p-dot.online { background: #608f75; }
.p-dot.pending, .p-dot.warning { background: #b58f50; }

.p-hero-card {
  margin-top: 0;
  padding: 24px 26px;
  border-radius: 22px;
  background: linear-gradient(145deg, rgba(255, 255, 255, 0.56) 0%, rgba(244, 249, 248, 0.40) 100%);
  border: 1px solid rgba(255, 255, 255, 0.80);
  -webkit-backdrop-filter: blur(18px) saturate(118%);
  backdrop-filter: blur(18px) saturate(118%);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.92), 0 14px 36px rgba(24, 46, 56, 0.08);
}
.p-hero {
  display: grid;
  grid-template-columns: minmax(0, 1.15fr) auto;
  align-items: center;
  gap: 16px;
  min-height: 214px;
  padding: 2px 0;
}
.p-hero-text { position: relative; z-index: 1; min-width: 0; }
.p-hero-text h1 { font-size: clamp(24px, 2.7vw, 34px); font-weight: 600; letter-spacing: -.6px; margin-bottom: 8px; overflow-wrap: anywhere; }

.p-device-art {
  position: relative;
  display: grid;
  place-items: center;
  justify-self: center;
  width: 184px;
  max-width: 100%;
  height: 140px;
  perspective: 800px;
  flex: none;
}
.p-hero .p-device-art {
  width: 148px;
  height: 114px;
}
.p-host-home-card {
  flex: 1;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  gap: 14px;
  min-width: 0;
  padding: 22px 24px;
  border-radius: 22px;
  background: linear-gradient(150deg, rgba(255, 255, 255, 0.60) 0%, rgba(242, 248, 247, 0.42) 100%);
  border: 1px solid rgba(255, 255, 255, 0.84);
  -webkit-backdrop-filter: blur(18px) saturate(118%);
  backdrop-filter: blur(18px) saturate(118%);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.94), 0 14px 34px rgba(24, 46, 56, 0.08);
}
.p-host-home-top, .p-host-home-bottom {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
}
.p-host-home-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 10px; }
.p-host-home-head h2 { font-size: 17px; font-weight: 600; margin-top: 2px; }
.p-host-chips { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
.p-host-chip {
  display: inline-flex; align-items: center; gap: 5px;
  padding: 3px 9px; border-radius: 999px;
  background: rgba(255, 255, 255, 0.56);
  border: 1px solid rgba(255, 255, 255, 0.84);
  color: var(--muted); font-size: 11px; font-weight: 500;
}
.p-host-chip.is-ready {
  color: #2f654e;
  background: rgba(96, 143, 117, 0.13);
  border-color: rgba(96, 143, 117, 0.24);
}
.p-host-qr-wrap {
  display: flex; align-items: center; gap: 14px; padding: 12px 14px;
  border-radius: 16px; background: rgba(255, 255, 255, 0.76);
  border: 1px solid rgba(255, 255, 255, 0.92);
}
.p-host-qr-svg {
  flex: none; border-radius: 11px; overflow: hidden;
  border: 1px solid rgba(61, 89, 100, 0.10); background: #ffffff; padding: 4px;
}
.p-host-qr-meta { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 6px; }
.p-host-quick-list {
  padding: 4px 12px; border-radius: 15px;
  background: rgba(255, 255, 255, 0.44);
  border: 1px solid rgba(255, 255, 255, 0.72);
}
.p-host-quick-row {
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  padding: 9px 0; border-bottom: 1px solid var(--line);
}
.p-host-quick-row:last-child { border-bottom: 0; }
.p-host-quick-row strong { display: block; font-size: 12.5px; font-weight: 600; }
.p-host-quick-row small { display: block; font-size: 11px; color: var(--muted); }
.p-host-inline-pwd {
  display: flex; align-items: center; gap: 8px; flex-wrap: wrap;
  padding: 10px 12px; border-radius: 12px;
  background: rgba(255, 255, 255, 0.68); border: 1px solid rgba(255, 255, 255, 0.88);
}
.p-host-inline-pwd .p-field { flex: 1; min-width: 130px; padding: 7px 10px; }
.p-display-object {
  position: relative;
  width: 184px;
  max-width: 100%;
  height: 140px;
  transform: rotateY(-10deg) rotateX(5deg);
}
.p-hero .p-display-object {
  width: 148px;
  height: 114px;
}
.p-glass-screen {
  position: absolute;
  inset: 0 4px 26px;
  display: grid;
  place-items: center;
  border-radius: 16px;
  overflow: hidden;
  border: 1px solid #ffffffe0;
  background: linear-gradient(140deg, #ffffff52, #eef7f31f 65%, #ffffff47);
  -webkit-backdrop-filter: blur(8px) saturate(108%);
  backdrop-filter: blur(8px) saturate(108%);
  box-shadow: inset 2px 2px 0 #ffffffab, inset -2px -2px 0 #ffffff38, 0 11px 22px #2f525d1f;
  color: #3a596a9c;
}
.p-hero .p-glass-screen {
  inset: 0 3px 22px;
  border-radius: 14px;
}
.p-glass-screen::after {
  content: "";
  position: absolute;
  width: 145%; height: 110%;
  left: -18%; bottom: -66%;
  border-radius: 50%;
  transform: rotate(-17deg);
  background: linear-gradient(155deg, #ffffff5c, #ffffff0a);
  border-top: 1px solid #ffffff91;
  pointer-events: none;
}
.p-glass-neck {
  position: absolute; left: calc(50% - 13px); bottom: 6px; width: 26px; height: 22px;
  background: linear-gradient(90deg, #ffffff21, #f9ffff85 47%, #ffffff28);
  border-inline: 1px solid #ffffff8c;
  border-radius: 0 0 7px 7px;
}
.p-hero .p-glass-neck {
  left: calc(50% - 11px); bottom: 5px; width: 22px; height: 18px;
}
.p-glass-foot {
  position: absolute; left: calc(50% - 38px); bottom: 0; width: 76px; height: 8px;
  background: linear-gradient(#ffffffb3, #ffffff4d);
  border: 1px solid #ffffffb3;
  border-radius: 50% 50% 35% 35%;
  box-shadow: 0 7px 12px #334f5524;
}
.p-hero .p-glass-foot {
  left: calc(50% - 30px); bottom: 0; width: 60px; height: 7px;
}

.p-connect-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-top: 20px; }
#piulink-demo .p-connect-button.p-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  min-width: 158px;
  min-height: 46px;
  padding: 11px 22px;
  border-radius: 14px;
  background: linear-gradient(145deg, #ffffffc4, #eef5f38c);
  color: #213b48;
  border: 1px solid #ffffffc9;
  box-shadow: inset 0 1px 1px #ffffffe6, 0 5px 13px #38515c14;
  -webkit-backdrop-filter: blur(12px);
  backdrop-filter: blur(12px);
  font-weight: 600;
}
#piulink-demo .p-connect-button.p-btn:hover {
  background: linear-gradient(145deg, #ffffffde, #f0f8f5b3);
  color: #213b48;
  box-shadow: inset 0 1px 1px #ffffffe6, 0 7px 17px #38515c1f;
}
.p-cancel { background: transparent; padding: 10px 12px; }
.p-progress {
  height: 3px;
  max-width: 280px;
  background: #dae2dd;
  border-radius: 3px;
  overflow: hidden;
  margin-top: 12px;
}
.p-progress:not(.is-active) { display: none; }
.p-progress > span {
  display: block;
  height: 100%;
  width: 100%;
  background: #73938a;
  border-radius: inherit;
  transform-origin: left;
  transition: transform .45s;
}
.p-mini-progress {
  height: 3px;
  background: #dae2dd;
  border-radius: 3px;
  overflow: hidden;
  margin-top: 8px;
}
.p-mini-progress > span {
  display: block;
  height: 100%;
  background: #73938a;
  border-radius: inherit;
  transition: width .35s;
}

.p-connect-status { margin: 8px 0 0; color: var(--muted); font-size: 13px; }
.p-device-group {
  margin-top: 16px;
  padding: 12px 18px 6px;
  border-radius: 18px;
  background: rgba(255, 255, 255, 0.36);
  border: 1px solid rgba(255, 255, 255, 0.64);
  -webkit-backdrop-filter: blur(14px) saturate(112%);
  backdrop-filter: blur(14px) saturate(112%);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.78);
}
.p-other-head { display: flex; justify-content: space-between; align-items: center; margin: 4px 4px 8px; color: var(--muted); font-size: 12px; }
.p-device-row { display: flex; align-items: center; gap: 12px; border-bottom: 1px solid #ffffff47; padding: 8px 0; }
.p-device-group .p-device-row:last-child { border-bottom: 0; }
.p-device-main {
  display: flex; align-items: center; gap: 13px; flex: 1; min-width: 0;
  text-align: left; background: transparent; border-radius: 10px; padding: 8px;
}
.p-device-main.is-selected { background: #ffffff40; }
.p-device-main:hover, .p-ghost:hover, .p-icon-button:hover, .p-host-entry:hover { background: #ffffff38; }
.p-device-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-device-meta { display: flex; align-items: center; gap: 6px; color: var(--muted); white-space: nowrap; }

.p-footer-bar {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px 16px;
  margin-top: 0;
  padding: 12px 0 16px;
  border-top: 1px solid rgba(255, 255, 255, 0.48);
}
#piulink-demo .p-host-entry {
  display: inline-flex; align-items: center; justify-content: flex-start; gap: 8px;
  width: auto; margin-top: 0; padding: 8px 12px; border-radius: 11px;
  background: rgba(255, 255, 255, 0.28);
  border: 1px solid rgba(255, 255, 255, 0.52);
  text-align: left; color: var(--muted);
}
#piulink-demo .p-host-entry:hover { background: rgba(255, 255, 255, 0.56); color: var(--ink); }
.p-community-strip {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
#piulink-demo .p-community-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 32px;
  padding: 5px 11px;
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.34);
  border: 1px solid rgba(255, 255, 255, 0.58);
  color: var(--muted);
  font-size: 12px;
  font-weight: 500;
}
#piulink-demo .p-community-pill:hover {
  background: rgba(255, 255, 255, 0.72);
  border-color: rgba(255, 255, 255, 0.90);
  color: var(--ink);
  box-shadow: 0 3px 10px rgba(24, 46, 56, 0.08);
}
#piulink-demo .p-community-pill.is-accent {
  color: var(--accent);
  background: rgba(61, 89, 100, 0.10);
  border-color: rgba(61, 89, 100, 0.18);
}
#piulink-demo .p-community-pill.is-accent:hover {
  background: rgba(61, 89, 100, 0.18);
  color: var(--ink);
}

.p-empty {
  display: flex; flex-direction: column; align-items: center; justify-content: center;
  min-height: 310px; text-align: center; gap: 14px; padding: 26px 24px;
  border-radius: 22px;
  background: linear-gradient(145deg, rgba(255, 255, 255, 0.56) 0%, rgba(244, 249, 248, 0.40) 100%);
  border: 1px solid rgba(255, 255, 255, 0.80);
  -webkit-backdrop-filter: blur(18px) saturate(118%);
  backdrop-filter: blur(18px) saturate(118%);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.92), 0 14px 36px rgba(24, 46, 56, 0.08);
}
.p-empty h1 { font-size: 26px; font-weight: 600; }

#piulink-demo .p-btn { display: inline-flex; align-items: center; justify-content: center; gap: 8px; min-height: 34px; border-radius: 10px; padding: 8px 14px; white-space: nowrap; cursor: pointer; transition: background .16s, transform .16s, box-shadow .18s; }
#piulink-demo .p-primary { background: var(--accent); color: #ffffff; }
#piulink-demo .p-primary:hover { background: #304e54; color: #ffffff; }
#piulink-demo .p-secondary { background: #ffffff5c; border: 1px solid #ffffff70; color: var(--ink); }
#piulink-demo .p-secondary:hover { background: #ffffff8f; }
#piulink-demo .p-ghost { background: transparent; color: var(--ink); }
.p-icon-button { display: inline-flex; align-items: center; justify-content: center; width: 36px; height: 36px; flex: none; background: transparent; }
#p-feature-menu {
  background: #ffffff2e; border: 1px solid #ffffff47; border-radius: 50%;
  -webkit-backdrop-filter: blur(12px); backdrop-filter: blur(12px);
}
.p-text-button { display: inline-flex; align-items: center; gap: 6px; padding: 6px 8px; background: #ffffff52; border-radius: 8px; font-weight: 600; }
.p-text-button:hover { background: #ffffff88; }
#piulink-demo .p-danger { background: #f0e2dd; color: #974a45; }
#piulink-demo .p-danger:hover { background: #e8d5ce; }
.p-wide { width: 100%; margin-top: 15px; }

.p-field { display: block; width: 100%; padding: 10px 12px; border: 1px solid #607f8129; border-radius: 11px; background: #ffffff99; color: var(--ink); user-select: text; }
.p-field::placeholder { color: #8a9690; }
.p-form-field { display: block; margin: 13px 0 6px; font-size: 13px; font-weight: 500; }
.p-form-error { color: #a34c49; margin-top: 8px; font-size: 12px; }
.p-note { color: var(--muted); font-size: 11.5px; line-height: 1.65; margin-top: 10px; }
.p-divider-label { display: flex; align-items: center; gap: 12px; margin: 18px 0 10px; color: var(--muted); font-size: 11px; }
.p-divider-label::before, .p-divider-label::after { content: ""; height: 1px; flex: 1; background: var(--line); }

#p-overlay {
  position: absolute;
  inset: 0;
  z-index: 30;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: rgba(24, 42, 52, 0.36);
  -webkit-backdrop-filter: blur(34px) saturate(132%);
  backdrop-filter: blur(34px) saturate(132%);
  animation: p-matte-fade .2s both;
}
#p-window.is-heavy-modal #p-overlay {
  background: rgba(22, 38, 48, 0.44);
  -webkit-backdrop-filter: blur(48px) saturate(140%);
  backdrop-filter: blur(48px) saturate(140%);
}
#p-modal {
  width: 100%;
  max-width: 520px;
  max-height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  border: 1px solid rgba(255, 255, 255, 0.94);
  border-radius: 22px;
  background: linear-gradient(160deg, rgba(255, 255, 255, 0.94) 0%, rgba(246, 250, 249, 0.90) 52%, rgba(238, 245, 244, 0.88) 100%);
  -webkit-backdrop-filter: blur(54px) saturate(145%);
  backdrop-filter: blur(54px) saturate(145%);
  box-shadow: inset 0 1.5px 0 rgba(255, 255, 255, 0.98), inset 0 -1px 0 rgba(255, 255, 255, 0.50), 0 28px 72px rgba(16, 32, 42, 0.24), 0 4px 16px rgba(16, 32, 42, 0.08);
  animation: p-matte-sheet .22s both;
}
#p-modal.p-modal-wide { max-width: 700px; }
#p-modal-content { display: flex; flex-direction: column; min-height: 0; max-height: 100%; }
.p-modal-head { display: flex; align-items: center; justify-content: space-between; gap: 15px; padding: 20px 24px 10px; flex: none; }
.p-modal-head h2 { font-size: 18px; font-weight: 600; line-height: 1.3; }
.p-modal-body { padding: 10px 24px 20px; overflow: auto; flex: 1; min-height: 0; scrollbar-width: thin; }
.p-modal-body > p { margin-bottom: 10px; }
.p-modal-group {
  padding: 12px 16px;
  border-radius: 16px;
  background: rgba(255, 255, 255, 0.56);
  border: 1px solid rgba(255, 255, 255, 0.80);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.86);
  margin-bottom: 12px;
}
.p-modal-group:last-child { margin-bottom: 0; }
.p-modal-group-title {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--muted);
  letter-spacing: 0.2px;
  margin-bottom: 6px;
}
.p-about-hero {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  flex-wrap: wrap;
}
.p-about-id { display: flex; align-items: center; gap: 12px; min-width: 0; }
.p-about-mark {
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  border-radius: 14px;
  background: linear-gradient(145deg, rgba(255, 255, 255, 0.94), rgba(226, 238, 237, 0.84));
  border: 1px solid rgba(255, 255, 255, 0.96);
  box-shadow: inset 0 1px 0 #ffffff, 0 6px 16px rgba(24, 46, 56, 0.10);
  color: var(--accent);
  flex: none;
}
.p-about-meta h3 { font-size: 15.5px; font-weight: 600; margin-bottom: 2px; }
.p-about-meta p { color: var(--muted); font-size: 12px; }
.p-social-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
  margin-top: 6px;
}
#piulink-demo .p-social-card {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 10px 12px;
  border-radius: 12px;
  background: rgba(255, 255, 255, 0.62);
  border: 1px solid rgba(255, 255, 255, 0.85);
  text-align: left;
}
#piulink-demo .p-social-card:hover {
  background: rgba(255, 255, 255, 0.92);
  box-shadow: 0 4px 12px rgba(24, 46, 56, 0.08);
}
.p-social-card-icon {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  border-radius: 9px;
  background: rgba(61, 89, 100, 0.10);
  color: var(--accent);
  flex: none;
}
.p-social-card-body { flex: 1; min-width: 0; }
.p-social-card-body strong { display: block; font-size: 12.5px; font-weight: 600; }
.p-social-card-body small { display: block; color: var(--muted); font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-modal-foot { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: 9px; padding: 14px 24px; border-top: 1px solid #ffffff6b; background: #ffffff16; flex: none; }

#p-context {
  position: absolute;
  z-index: 40;
  min-width: 215px;
  padding: 6px;
  border: 1px solid #ffffff99;
  border-radius: 14px;
  background: linear-gradient(145deg, #ffffffb8, #edf5f2b0);
  -webkit-backdrop-filter: blur(23px) saturate(110%);
  backdrop-filter: blur(23px) saturate(110%);
  box-shadow: inset 0 1px 0 #ffffffc7, 0 12px 35px #223e4821;
  animation: p-matte-sheet .14s both;
}
.p-menu-item { display: flex; align-items: center; gap: 10px; width: 100%; padding: 9px 11px; text-align: left; background: transparent; }
.p-menu-item:hover, .p-list-item:hover { background: #ffffff66; }
.p-menu-divider { height: 1px; background: var(--line); margin: 4px 0; }
.p-list-item { display: flex; align-items: center; gap: 11px; width: 100%; padding: 12px 10px; border-bottom: 1px solid var(--line); background: transparent; text-align: left; border-radius: 10px; }
.p-list-item:last-child { border-bottom: 0; }
.p-list-item > span { flex: 1; min-width: 0; }
.p-list-item small { display: block; color: var(--muted); margin-top: 2px; }

.p-app-toolbar {
  display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 14px;
}
.p-app-toolbar .p-field { flex: 1; min-width: 180px; }
.p-app-toolbar .p-tabs { margin-bottom: 0; }
.p-app-grid {
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px;
}
@media (max-width: 560px) {
  .p-app-grid { grid-template-columns: 1fr; }
}
.p-app-tile {
  position: relative; display: flex; align-items: center; gap: 10px;
  padding: 10px 10px 10px 12px; border-radius: 16px;
  background: linear-gradient(155deg, rgba(255,255,255,0.68), rgba(242,248,247,0.52));
  border: 1px solid rgba(255,255,255,0.88);
  box-shadow: inset 0 1px 0 rgba(255,255,255,0.92), 0 4px 14px rgba(26,45,54,0.05);
  transition: transform .14s, background .16s, box-shadow .18s;
}
.p-app-tile:hover {
  background: rgba(255,255,255,0.88);
  box-shadow: inset 0 1px 0 rgba(255,255,255,0.96), 0 8px 20px rgba(26,45,54,0.09);
  transform: translateY(-1px);
}
.p-app-launch {
  display: flex; align-items: center; gap: 11px; flex: 1; min-width: 0;
  background: transparent; text-align: left; padding: 2px 0; border-radius: 10px;
}
.p-app-badge {
  width: 38px; height: 38px; border-radius: 11px; flex: none;
  display: grid; place-items: center; font-weight: 680; font-size: 14px;
  background: rgba(61, 89, 100, 0.10); color: var(--accent);
  border: 1px solid rgba(255,255,255,0.8);
}
.p-app-badge.is-desktop { background: rgba(63, 138, 104, 0.14); color: #2b6b4f; }
.p-app-badge.is-game { background: rgba(78, 99, 140, 0.14); color: #3c517a; }
.p-app-badge.is-tool { background: rgba(140, 98, 34, 0.12); color: #7c561d; }
.p-app-info { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.p-app-info strong {
  display: block; font-size: 13.5px; font-weight: 600;
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}
.p-app-info small {
  display: block; font-size: 11.5px; color: var(--muted);
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}
.p-app-actions { display: flex; align-items: center; gap: 2px; flex: none; }
.p-app-arrow { color: var(--muted); opacity: 0.65; }
.p-app-tile:hover .p-app-arrow { color: var(--accent); opacity: 1; }
.p-star-btn.is-fav { color: #c2882b; }

.p-scope-switch {
  display: inline-flex; align-items: center; gap: 4px; padding: 4px; border-radius: 999px;
  background: rgba(61, 89, 100, 0.08); border: 1px solid rgba(255, 255, 255, 0.85);
  margin-bottom: 12px;
}
#piulink-demo .p-scope-btn {
  min-height: 30px; padding: 5px 15px; border-radius: 999px; background: transparent;
  color: var(--muted); font-size: 12.5px; font-weight: 600;
}
#piulink-demo .p-scope-btn.is-active {
  background: #ffffff; color: var(--ink);
  box-shadow: 0 2px 8px rgba(24, 46, 56, 0.10);
}
.p-port-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-top: 8px; }
.p-port-row .p-field { width: 126px; padding: 7px 10px; }

.p-tabs { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-bottom: 12px; }
.p-tab {
  padding: 6px 12px; min-height: 30px; border-radius: 999px;
  background: #ffffff40; border: 1px solid #ffffff66; color: var(--muted); font-size: 12px; font-weight: 500;
}
.p-tab:hover { background: #ffffff70; color: var(--ink); }
.p-tab.is-active { background: var(--accent); border-color: var(--accent); color: #ffffff; }

.p-badge {
  display: inline-flex; align-items: center; gap: 4px;
  padding: 2px 8px; border-radius: 999px;
  background: #3d596418; color: var(--accent); font-size: 11px; font-weight: 600;
}
.p-badge.p-badge-warn { background: #b58f5024; color: #8c6222; }

.p-setting-row { display: flex; align-items: center; justify-content: space-between; gap: 15px; padding: 11px 0; border-bottom: 1px solid var(--line); }
.p-setting-row:last-child { border-bottom: 0; }
.p-setting-row small { display: block; margin-top: 2px; color: var(--muted); }
.p-setting-row select { width: auto; max-width: 58%; background: #ffffff8c; border: 1px solid #607f8129; border-radius: 10px; padding: 7px 11px; color: var(--ink); }
.p-switch { appearance: none; display: inline-block; flex: none; width: 34px; height: 20px; border-radius: 20px; background: #c5cfc5; position: relative; cursor: pointer; border: 0; }
.p-switch::after { content: ""; position: absolute; top: 3px; left: 3px; width: 14px; height: 14px; border-radius: 50%; background: white; transition: transform .18s; }
.p-switch:checked { background: #587c6f; }
.p-switch:checked::after { transform: translateX(14px); }
.p-range { width: 100%; accent-color: var(--accent); }

.p-pin { display: flex; justify-content: center; gap: 16px; font-size: 36px; font-weight: 600; padding: 20px 12px; background: #ffffff57; border-radius: 15px; margin: 14px 0; }
.p-banner { display: flex; align-items: center; gap: 9px; padding: 12px; background: #ffffff57; border-radius: 12px; margin: 10px 0; flex-wrap: wrap; }
.p-banner small { margin-left: auto; color: var(--muted); }
.p-banner.p-error { background: #f4e7e1b3; color: #934d45; }
.p-inline-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 12px; }
.p-discovery { display: grid; justify-items: center; gap: 10px; padding: 24px 12px; text-align: center; }
.p-scan { display: grid; place-items: center; width: 70px; height: 70px; border-radius: 22px; background: #e2ebe4; color: #617c6c; }
.p-empty-state { display: grid; justify-items: center; gap: 10px; padding: 22px 12px; text-align: center; }

.p-qr-box {
  display: flex; flex-direction: column; align-items: center; gap: 10px;
  padding: 18px; background: #ffffffd6; border-radius: 16px; border: 1px solid #ffffff;
  margin: 12px 0;
}

.p-terminal {
  overflow: hidden;
  background: linear-gradient(145deg, #e7efefcc, #dce7e5b8);
  color: var(--ink);
  border: 1px solid #ffffffb8;
  border-radius: 14px;
  box-shadow: inset 0 1px 0 #ffffffd9, 0 6px 20px #2b464f14;
}
.p-terminal-top {
  display: flex; align-items: center; justify-content: space-between;
  padding: 10px 14px; background: #ffffff52; color: var(--ink);
  font-weight: 600; border-bottom: 1px solid var(--line);
}
.p-terminal-top small {
  padding: 2px 8px; border-radius: 999px; background: #3d59641a; color: var(--accent); font-weight: 600;
}
.p-terminal-log {
  min-height: 170px; max-height: 240px; overflow: auto; white-space: pre-wrap; word-break: break-all;
  padding: 14px; font: 12px/1.65 ui-monospace, SFMono-Regular, Consolas, monospace;
  color: #203138; margin: 0; user-select: text;
}
.p-terminal-form {
  display: flex; align-items: center; gap: 8px; padding: 8px 12px;
  background: #ffffff4a; border-top: 1px solid var(--line);
}
.p-terminal-form label { color: var(--accent); font-weight: 600; font-family: ui-monospace, SFMono-Regular, Consolas, monospace; }
.p-terminal-form input {
  min-width: 0; flex: 1; background: transparent; border: 0; color: var(--ink);
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace; outline: none; user-select: text;
}

.p-log-box {
  max-height: 200px; overflow: auto; white-space: pre-wrap; word-break: break-all;
  padding: 12px; border-radius: 12px; background: #ffffff82; border: 1px solid #607f8129;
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
  bottom: 24px;
  left: 50%;
  transform: translate(-50%, 8px);
  max-width: calc(100% - 32px);
  padding: 11px 17px;
  border-radius: 13px;
  background: #2c434de6;
  border: 1px solid #ffffff38;
  -webkit-backdrop-filter: blur(16px);
  backdrop-filter: blur(16px);
  color: #f5f8f9;
  box-shadow: 0 10px 26px #1d2f2b2e;
  animation: p-toast-in .18s both;
}

.p-connecting .p-device-art { opacity: .65; }
.p-spinner { animation: p-matte-spin .85s linear infinite; }

/* Solid & reduced motion overrides */
#piulink-demo.p-solid #p-window::before { background: #f3f7f5; -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid #p-overlay { background: rgba(24, 42, 52, 0.42); -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid #p-window.is-modal-open #p-home { filter: none; opacity: 0.55; transform: none; pointer-events: none; }
#piulink-demo.p-solid .p-hero-card,
#piulink-demo.p-solid .p-host-home-card,
#piulink-demo.p-solid .p-empty,
#piulink-demo.p-solid .p-device-group,
#piulink-demo.p-solid .p-modal-group { background: #eef4f3; -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid .p-settings-popover { background: #f4f8f5; -webkit-backdrop-filter: none; backdrop-filter: none; }
#piulink-demo.p-solid #p-modal, #piulink-demo.p-solid #p-context {
  background: #f4f8f5; -webkit-backdrop-filter: none; backdrop-filter: none;
}
#piulink-demo.p-solid .p-glass-screen { background: #dce7e8; }
#piulink-demo.p-reduced-motion *, #piulink-demo.p-reduced-motion *::before, #piulink-demo.p-reduced-motion *::after {
  animation: none !important; transition: none !important;
}

@keyframes p-matte-spin { to { transform: rotate(360deg); } }
@keyframes p-matte-fade { from { opacity: 0; } to { opacity: 1; } }
@keyframes p-matte-sheet { from { opacity: 0; transform: translateY(12px); } to { opacity: 1; transform: translateY(0); } }
@keyframes p-toast-in { from { opacity: 0; transform: translate(-50%, 20px); } to { opacity: 1; transform: translate(-50%, 8px); } }
"#;
