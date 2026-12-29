pub(super) const LINUX_SHELL_CSS: &str = r#"
/* ============================================================================
   PiuLink V6.6 Desktop Design System (Linux & macOS Shared WebView UI)
   ============================================================================ */
:root,
:root[data-theme="light"],
#piulink-app[data-theme="light"] {
  color-scheme: light;
  --font: -apple-system, BlinkMacSystemFont, "Segoe UI Variable Text", "Segoe UI", "PingFang SC", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif;
  --ease: cubic-bezier(.16, .9, .29, 1);
  --bg: #f5f7fb;
  --paper: #ffffff;
  --soft: #f1f4f9;
  --glass: #ffffffeb;
  --text: #182238;
  --ink: #182238;
  --sub: #5d6c82;
  --mute: #718096;
  --line: #e5eaf1;
  --border: #e5eaf1;
  --hover: #edf1f9;
  --blue: #315fdf;
  --accent: #3261e7;
  --accent-hover: #244ece;
  --tint: #edf3ff;
  --live: #087f60;
  --mint: #e2f6ed;
  --warn: #ab600c;
  --sand: #fff3df;
  --red: #c7424b;
  --rose: #fff0ef;
  --shadow: 0 3px 9px rgba(22, 44, 83, .025), 0 1px 3px rgba(22, 44, 83, .018);
  --veil: rgba(22, 37, 68, .28);
  --knob: #c6cfde;
}

:root[data-theme="dark"],
#piulink-app[data-theme="dark"] {
  color-scheme: dark;
  --bg: #0e1420;
  --paper: #181f2e;
  --soft: #222c3e;
  --glass: #181f2ef0;
  --text: #f0f4ff;
  --ink: #f0f4ff;
  --sub: #b1bdd1;
  --mute: #96a7bf;
  --line: #2c374b;
  --border: #2c374b;
  --hover: #2a364c;
  --blue: #94b7ff;
  --accent: #3261e7;
  --accent-hover: #244ece;
  --tint: #20365a;
  --live: #63dfb6;
  --mint: #13392f;
  --warn: #ffc97e;
  --sand: #46331f;
  --red: #ff949a;
  --rose: #47212c;
  --shadow: none;
  --veil: rgba(5, 9, 19, .53);
  --knob: #46546b;
}

* {
  box-sizing: border-box;
  scrollbar-width: thin;
  scrollbar-color: var(--line) transparent;
}

html, body {
  margin: 0;
  padding: 0;
  height: 100%;
  overflow: hidden;
  font: 14px/1.5 var(--font);
  color: var(--text);
  background: var(--bg);
  font-variant-numeric: tabular-nums;
  -webkit-font-smoothing: antialiased;
}

button, input, textarea, select {
  font: inherit;
  color: inherit;
}

button, select {
  cursor: pointer;
}

button {
  background: none;
  border: 0;
  padding: 0;
  line-height: 1.4;
  white-space: nowrap;
  flex-shrink: 0;
  transition: background-color .16s, border-color .16s, color .16s, box-shadow .16s, transform .16s;
}

button:active:not(:disabled) {
  transform: scale(.975);
}

button:disabled {
  cursor: default;
  opacity: .43;
}

:focus-visible {
  outline: 3px solid rgba(97, 138, 255, .67);
  outline-offset: 2px;
}

h1, h2, h3, h4, p {
  margin: 0;
}

h1 {
  font-size: 27px;
  font-weight: 660;
  letter-spacing: -.55px;
  line-height: 1.32;
}

h2 {
  font-size: 17px;
  font-weight: 650;
  letter-spacing: -.21px;
  line-height: 1.45;
}

h3 {
  font-size: 15px;
  font-weight: 620;
}

h4 {
  font-size: 13.5px;
  font-weight: 620;
  color: var(--text);
}

svg {
  vertical-align: middle;
  flex-shrink: 0;
}

/* App Shell: Top Bar + Scrollable Main */
.pl-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
  overflow: hidden;
  background: var(--bg);
  color: var(--text);
}

/* Unified V6.6 Top Bar */
.pl-top {
  flex: none;
  background: var(--paper);
  border-bottom: 1px solid var(--line);
  z-index: 20;
}

.pl-topinner,
.pl-container {
  margin: 0 auto;
  width: min(1136px, 90%);
}

.pl-topinner {
  height: 71px;
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
}

.pl-brand {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  padding: 0;
}

.pl-brand-title {
  font-weight: 720;
  font-size: 21px;
  letter-spacing: -.75px;
  line-height: 1;
}

.pl-brand-sub {
  font-size: 11px;
  font-weight: 560;
  color: var(--sub);
  background: var(--soft);
  padding: 2px 7px;
  border-radius: 6px;
  margin-left: 2px;
}

.pl-mainnav {
  display: flex;
  align-items: center;
  gap: 5px;
  position: absolute;
  left: 50%;
  top: 0;
  height: 100%;
  transform: translateX(-50%);
}

.pl-mainnav .pl-nav-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  height: 100%;
  padding: 0 20px;
  font-size: 14px;
  font-weight: 550;
  color: var(--sub);
  position: relative;
  border-radius: 0;
  background: transparent;
}

.pl-mainnav .pl-nav-btn:hover {
  color: var(--blue);
  background: transparent;
}

.pl-mainnav .pl-nav-btn.active,
.pl-mainnav .pl-nav-btn.on {
  color: var(--blue);
  font-weight: 630;
}

.pl-mainnav .pl-nav-btn.active::after,
.pl-mainnav .pl-nav-btn.on::after {
  content: "";
  position: absolute;
  bottom: -1px;
  left: 15px;
  right: 15px;
  height: 3px;
  border-radius: 2px 2px 0 0;
  background: var(--blue);
}

.pl-topacts {
  display: flex;
  align-items: center;
  gap: 10px;
}

.pl-top-diag {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 34px;
  padding: 0 11px;
  border-radius: 9px;
  font-size: 13px;
  font-weight: 540;
  color: var(--sub);
  background: transparent;
}

.pl-top-diag svg {
  color: var(--live);
}

.pl-top-diag:hover {
  background: var(--hover);
  color: var(--blue);
}

.pl-top-diag.active,
.pl-top-diag.on {
  background: var(--tint);
  color: var(--blue);
  font-weight: 600;
}

.pl-top-util {
  height: 34px;
  padding: 0 10px;
  border-radius: 9px;
  font-size: 12.5px;
  font-weight: 550;
  color: var(--sub);
  background: var(--soft);
  border: 1px solid transparent;
}

.pl-top-util:hover {
  background: var(--hover);
  color: var(--text);
}

/* Main Scrollable Canvas */
.pl-main {
  flex: 1;
  overflow-y: auto;
  overflow-x: hidden;
  min-height: 0;
  padding: 0 0 54px;
  position: relative;
}

.pl-main::-webkit-scrollbar {
  width: 6px;
}

.pl-main::-webkit-scrollbar-thumb {
  background: var(--line);
  border-radius: 6px;
}

.pl-tab {
  display: none;
}

.pl-tab.active {
  display: block;
}

/* Page Title Row (Home / Files) */
.pl-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin: clamp(23px, 3.6vh, 38px) 0 22px;
  flex-wrap: wrap;
}

.pl-header h1 {
  margin: 0;
}

.pl-header p {
  margin-top: 4px;
}

.pl-muted {
  color: var(--sub);
  font-size: 13px;
  line-height: 1.55;
}

.pl-actions {
  display: flex;
  gap: 9px;
  flex-wrap: wrap;
  align-items: center;
}

/* V6.6 Surface Cards */
.pl-card,
.surface {
  background: var(--paper);
  border: 1px solid var(--line);
  border-radius: 16px;
  box-shadow: var(--shadow);
  padding: 20px 22px;
  min-width: 0;
}

.pl-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 14px;
  background: var(--tint);
  border-color: transparent;
}

.pl-banner strong {
  color: var(--text);
  font-size: 14.5px;
  font-weight: 630;
}

.pl-livebar {
  background: var(--mint);
  border-color: transparent;
  color: var(--live);
  padding: 14px 18px;
  border-radius: 14px;
  margin-bottom: 16px;
}

/* Settings 3-Scope Role Switcher + Sub-tabs Bar */
.pl-settings-chrome {
  display: none;
  padding-top: 26px;
}

.pl-settings-chrome.visible {
  display: block;
}

.set-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding-bottom: 18px;
  margin-bottom: 26px;
  border-bottom: 1px solid var(--line);
  gap: 14px;
  flex-wrap: wrap;
  min-height: 54px;
}

.set-nav {
  display: flex;
  align-items: center;
  gap: 14px;
  flex-wrap: wrap;
  min-width: 0;
}

.roleseg {
  display: inline-flex;
  align-items: center;
  padding: 4px;
  border-radius: 12px;
  background: var(--soft);
  border: 1px solid var(--line);
  gap: 2px;
}

.roleseg button {
  padding: 7px 15px;
  border-radius: 9px;
  font-size: 13.5px;
  font-weight: 560;
  color: var(--sub);
  background: transparent;
  white-space: nowrap;
}

.roleseg button:hover {
  color: var(--text);
}

.roleseg button.on,
.roleseg button.active {
  background: var(--paper);
  color: var(--blue);
  font-weight: 640;
  box-shadow: 0 1px 3px rgba(15, 23, 42, .08);
}

.pl-rule {
  width: 1px;
  height: 18px;
  background: var(--line);
  flex: none;
}

.subtabs {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}

.subtabs button {
  padding: 7px 13px;
  border-radius: 9px;
  font-size: 13.5px;
  font-weight: 540;
  color: var(--sub);
  background: transparent;
  white-space: nowrap;
}

.subtabs button:hover {
  background: var(--hover);
  color: var(--text);
}

.subtabs button.on,
.subtabs button.active {
  background: var(--tint);
  color: var(--blue);
  font-weight: 630;
}

.subtabs[hidden] {
  display: none;
}

/* Horizontal Annotated Section Grid (.sec-list / .sec-row) */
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
  border-top: 1px solid var(--line);
}

.sec-meta {
  padding-top: 4px;
}

.sec-meta h2 {
  font-size: 15.5px;
  font-weight: 640;
  color: var(--text);
  letter-spacing: -.2px;
  line-height: 1.4;
}

.sec-meta p {
  font-size: 12.5px;
  color: var(--sub);
  line-height: 1.62;
  margin-top: 6px;
}

.sec-card {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.sec-card .surface {
  border-radius: 15px;
  padding: 0 22px;
}

.sec-card .surface.pad {
  padding: 20px 22px;
}

/* Rows inside Settings Surface */
.pl-srow {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 60px;
  padding: 13px 0;
}

.pl-srow + .pl-srow {
  border-top: 1px solid var(--line);
}

.pl-srow-label {
  flex: 1;
  min-width: 0;
}

.pl-srow-label > span,
.pl-srow-label > strong {
  display: block;
  font-size: 14px;
  font-weight: 540;
  color: var(--text);
}

.pl-srow-label small {
  display: block;
  font-size: 12.5px;
  margin-top: 2px;
  line-height: 1.5;
  color: var(--sub);
}

.pl-srow-widget {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  min-width: 0;
  flex-shrink: 0;
}

.pl-srow-widget .pl-input {
  width: auto;
  min-width: 132px;
}

.pl-srow-widget input[type="number"].pl-input {
  width: 112px;
  text-align: right;
}

.pl-srow-foot {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
  padding: 14px 0 18px;
  border-top: 1px solid var(--line);
}

/* Segmented Control (Mode Picker etc.) */
.pl-seg {
  display: inline-flex;
  align-items: center;
  border-radius: 10px;
  background: var(--soft);
  gap: 2px;
  padding: 3px;
}

.pl-seg .p-btn {
  border: 0;
  background: transparent;
  color: var(--sub);
  border-radius: 7.5px;
  min-height: 31px;
  padding: 0 14px;
  font-size: 13px;
  font-weight: 540;
  box-shadow: none;
}

.pl-seg .p-btn:hover {
  background: var(--hover);
  color: var(--text);
}

.pl-seg .p-btn.p-primary {
  background: var(--paper);
  color: var(--blue);
  font-weight: 640;
  box-shadow: 0 1px 4px rgba(20, 39, 60, .1), 0 0 0 1px rgba(21, 42, 67, .06);
}

/* Crisp V6.6 Pill Switch (wrapping native checkbox) */
.pl-switch {
  position: relative;
  display: inline-flex;
  align-items: center;
  cursor: pointer;
}

.pl-switch input[type="checkbox"] {
  appearance: none;
  -webkit-appearance: none;
  width: 40px;
  height: 23px;
  margin: 0;
  padding: 0;
  border: 0;
  border-radius: 50px;
  background: var(--knob);
  position: relative;
  cursor: pointer;
  transition: background-color .2s var(--ease);
}

.pl-switch input[type="checkbox"]::after {
  content: "";
  position: absolute;
  top: 3px;
  left: 3px;
  width: 17px;
  height: 17px;
  border-radius: 50%;
  background: #ffffff;
  box-shadow: 0 1px 3px rgba(24, 39, 76, .24);
  transition: transform .2s var(--ease);
}

.pl-switch input[type="checkbox"]:checked {
  background: #396af1;
}

.pl-switch input[type="checkbox"]:checked::after {
  transform: translateX(17px);
}

/* Grids & Lists (Devices / Files / SSH) */
.pl-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(310px, 1fr));
  gap: 16px;
}

.pl-host-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  transition: border-color .16s, box-shadow .16s;
}

.pl-host-card:hover {
  border-color: var(--blue);
}

.pl-row-between {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.pl-row-gap {
  display: flex;
  gap: 10px;
  align-items: center;
}

.pl-chips {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 8px;
}

.pl-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 7px;
  font-size: 12px;
  font-weight: 560;
  background: var(--soft);
  color: var(--sub);
}

.pl-badge.ok {
  background: var(--mint);
  color: var(--live);
}

.pl-badge.warn {
  background: var(--sand);
  color: var(--warn);
}

.pl-x {
  border: 0;
  background: transparent;
  color: inherit;
  cursor: pointer;
  font-weight: 700;
  padding: 0 2px;
}

/* Buttons */
.p-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  height: 38px;
  padding: 0 15px;
  border-radius: 10px;
  font-size: 13.5px;
  font-weight: 560;
  border: 1px solid var(--line);
  background: var(--paper);
  color: var(--text);
}

.p-btn:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}

.p-btn.p-primary {
  background: var(--accent);
  color: #ffffff;
  border-color: rgba(34, 75, 197, .13);
  box-shadow: 0 2px 4px rgba(27, 69, 181, .11);
}

.p-btn.p-primary:hover:not(:disabled) {
  background: var(--accent-hover);
  color: #ffffff;
}

.p-btn.p-tint {
  background: var(--tint);
  color: var(--blue);
  border-color: transparent;
}

.p-btn.p-soft {
  background: var(--soft);
  color: var(--text);
  border-color: transparent;
}

.p-btn.p-danger {
  background: var(--rose);
  color: var(--red);
  border-color: transparent;
}

.pl-mini-btn {
  height: 32px;
  padding: 0 12px;
  font-size: 12.5px;
  border-radius: 8px;
}

/* Inputs & Selects */
.pl-input {
  width: 100%;
  padding: 8px 12px;
  border-radius: 9px;
  border: 1px solid var(--line);
  background: var(--paper);
  color: var(--text);
  font-size: 13.5px;
  min-width: 0;
  transition: border-color .16s, box-shadow .16s;
}

.pl-input:focus {
  border-color: var(--blue);
  outline: none;
  box-shadow: 0 0 0 3px var(--tint);
}

.pl-input::placeholder {
  color: var(--mute);
}

select.pl-input {
  appearance: none;
  -webkit-appearance: none;
  padding-right: 30px;
  background-color: var(--soft);
  border-color: transparent;
  background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='14' height='14' viewBox='0 0 24 24' fill='none' stroke='%23718096' stroke-width='2'%3E%3Cpath d='m5 9 7 7 7-7'/%3E%3C/svg%3E");
  background-repeat: no-repeat;
  background-position: right 9px center;
}

.pl-form-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
  gap: 12px;
}

.pl-form-stack {
  display: flex;
  flex-direction: column;
  gap: 11px;
}

.pl-detail-cols {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 18px;
  margin-top: 14px;
}

.pl-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.pl-list-row {
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--soft);
  font-size: 13px;
}

/* Diagnostics & SSH Terminal Output */
.pl-pre {
  margin: 12px 0 0;
  padding: 16px 18px;
  border-radius: 11px;
  overflow-x: auto;
  background: #101b2e;
  color: #d2e0ff;
  font: 12.5px/1.65 Consolas, "JetBrains Mono", monospace;
  white-space: pre-wrap;
  word-break: break-word;
}

/* Spinner & Status Pill */
@keyframes pl-spin {
  to { transform: rotate(360deg); }
}

.pl-spinner {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
  border: 2px solid currentColor;
  border-right-color: transparent;
  border-radius: 50%;
  display: inline-block;
  animation: pl-spin 0.75s linear infinite;
}

.pl-status-pill {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 10px 13px;
  border-radius: 11px;
  background: var(--tint);
  border: 1px solid transparent;
  font-size: 13px;
  color: var(--blue);
}

/* Modals */
@keyframes pl-appear {
  from { opacity: 0; transform: translateY(7px) scale(.987); }
  to { opacity: 1; transform: none; }
}

.pl-modal {
  position: fixed;
  inset: 0;
  background: var(--veil);
  backdrop-filter: blur(5px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  z-index: 40;
}

.pl-modal-card {
  width: min(458px, 94vw);
  border-radius: 21px;
  padding: 23px 25px;
  background: var(--paper);
  border: 1px solid var(--line);
  box-shadow: 0 22px 72px rgba(14, 35, 65, .20), 0 2px 9px rgba(14, 35, 65, .07);
  animation: pl-appear .22s var(--ease);
}

.pl-modal-card h2 {
  font-size: 19px;
  margin-bottom: 14px;
}

/* Toast */
.pl-toast {
  position: fixed;
  bottom: 24px;
  left: 50%;
  transform: translateX(-50%);
  padding: 11px 17px;
  border-radius: 12px;
  background: #152039f2;
  box-shadow: 0 8px 26px rgba(16, 25, 49, .18);
  color: #ffffff;
  font-size: 13px;
  opacity: 0;
  pointer-events: none;
  transition: opacity 180ms ease;
  z-index: 60;
  max-width: 90%;
}

.pl-toast.show {
  opacity: 1;
}

.pl-toast.error {
  background: var(--red);
}

/* V6.6 Linux Suite Environment Readiness Strip & Virtual Display Cards */
.pl-env-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 16px;
}

.pl-env-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  border-radius: 999px;
  font-size: 12px;
  font-weight: 500;
  background: var(--soft);
  color: var(--sub);
  border: 1px solid var(--line);
}

.pl-env-pill.is-ok {
  background: var(--mint);
  color: var(--live);
  border-color: transparent;
}

.pl-env-pill.is-warn {
  background: var(--sand);
  color: var(--warn);
  border-color: transparent;
}

.pl-vdd-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
}

.pl-display-pill {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 12px;
  border-radius: 12px;
  background: var(--soft);
  border: 1px solid var(--line);
  font-size: 13px;
}

.pl-display-pill.is-virtual {
  background: var(--tint);
  border-color: rgba(50, 97, 231, .28);
}

.pl-badge.super {
  background: var(--tint);
  color: var(--blue);
  font-weight: 600;
}

.v6-hero-code-wrap {
  position: relative;
  width: 100%;
  display: flex;
  align-items: center;
}
.v6-hero-history-btn {
  position: absolute;
  right: 6px;
  height: 34px;
  padding: 0 10px;
  border: 1px solid rgba(255, 255, 255, .20);
  border-radius: 9px;
  background: rgba(255, 255, 255, .12);
  color: rgba(240, 246, 255, .94);
  font-size: 12.5px;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  cursor: pointer;
}
.v6-hero-history-btn:hover,
.v6-hero-history-btn.is-open {
  background: rgba(255, 255, 255, .24);
  border-color: rgba(255, 255, 255, .44);
}
.v6-hero-history-dropdown {
  position: absolute;
  top: calc(100% + 6px);
  left: 0;
  right: 0;
  z-index: 50;
  border-radius: 14px;
  background: rgba(14, 24, 48, .96);
  border: 1px solid rgba(255, 255, 255, .20);
  box-shadow: 0 14px 36px rgba(6, 12, 28, .48);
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
  background: rgba(255, 255, 255, .10);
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
  font-family: ui-monospace, Consolas, monospace;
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

@media (max-width: 860px) {
  .pl-mainnav {
    position: static;
    transform: none;
  }
  .sec-row {
    grid-template-columns: 1fr;
    gap: 12px;
  }
  .pl-detail-cols {
    grid-template-columns: 1fr;
  }
}
"#;
