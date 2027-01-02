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
  --blue: #3261e7;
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
  padding: 3px 10px;
  border-radius: 999px;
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
  background: linear-gradient(135deg, #4272f2, #3261e7);
  color: #ffffff;
  border-color: rgba(34, 75, 197, .16);
  box-shadow: 0 4px 12px rgba(50, 97, 231, .22);
}

.p-btn.p-primary:hover:not(:disabled) {
  background: linear-gradient(135deg, #3261e7, #244ece);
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

select.pl-input,
select.pl-select {
  appearance: none;
  -webkit-appearance: none;
  padding: 8px 30px 8px 12px;
  border-radius: 9px;
  border: 1px solid transparent;
  background-color: var(--soft);
  color: var(--text);
  font-size: 13.5px;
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
  max-height: calc(100vh - 32px);
  overflow-y: auto;
  box-sizing: border-box;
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
  visibility: hidden;
  pointer-events: none;
  transition: opacity 180ms ease, visibility 180ms ease;
  z-index: 60;
  max-width: 90%;
}

.pl-toast.show {
  opacity: 1;
  visibility: visible;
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

/* ============================================================================
   V6.7 Beginner-friendly Layout, Visual Polish & Palette Unification (Linux)
   ============================================================================ */
.pl-main {
  background:
    radial-gradient(1100px 520px at 12% -12%, rgba(50, 97, 231, .09), transparent 62%),
    radial-gradient(900px 460px at 106% -8%, rgba(8, 127, 96, .05), transparent 60%),
    var(--bg);
}
#piulink-app[data-theme="dark"] .pl-main {
  background:
    radial-gradient(1100px 560px at 10% -14%, rgba(64, 112, 255, .20), transparent 62%),
    radial-gradient(900px 480px at 108% -6%, rgba(99, 223, 182, .07), transparent 60%),
    var(--bg);
}
.pl-mainnav .pl-nav-btn.active::after,
.pl-mainnav .pl-nav-btn.on::after {
  box-shadow: 0 0 12px rgba(120, 160, 255, .55);
}

/* Glass cards: ambient shadow + dark-mode top 1px highlight */
.pl-card,
.surface {
  box-shadow: 0 10px 28px rgba(22, 44, 83, .06), 0 1px 3px rgba(22, 44, 83, .04);
}
#piulink-app[data-theme="dark"] .pl-card,
#piulink-app[data-theme="dark"] .surface {
  background: linear-gradient(180deg, rgba(255, 255, 255, .03), rgba(255, 255, 255, 0) 42%), var(--paper);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, .05), 0 14px 34px rgba(2, 6, 16, .30);
}

/* Home two-column split */
.pl-home-top {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 340px;
  gap: 22px;
  align-items: start;
}
.pl-home-left {
  min-width: 0;
  display: flex;
  flex-direction: column;
}

/* Step badges */
.v6-step-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 19px;
  height: 19px;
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
  background: var(--tint);
  color: var(--blue);
  border-color: transparent;
}

/* Role ① Hero Card */
.v6-hero-card {
  position: relative;
  overflow: visible;
  background: linear-gradient(125deg, #102a5c 0%, #1d4696 52%, #3261e7 100%) !important;
  border: none !important;
  color: #ffffff;
  padding: 20px 24px;
  margin-bottom: 18px;
  border-radius: 18px;
  box-shadow: 0 18px 42px rgba(18, 54, 121, .28), inset 0 1px 0 rgba(255, 255, 255, .14) !important;
}
.v6-hero-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-bottom: 6px;
  flex-wrap: wrap;
}
.v6-hero-eyebrow {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
  color: rgba(240, 246, 255, .94);
}
.v6-hero-pill {
  font-size: 11.5px;
  color: rgba(235, 244, 255, .92);
  background: rgba(255, 255, 255, .14);
  border: 1px solid rgba(255, 255, 255, .24);
  border-radius: 999px;
  padding: 2px 10px;
}
.v6-hero-title {
  margin: 2px 0 4px;
  font-size: 26px;
  font-weight: 680;
  color: #ffffff;
  letter-spacing: -0.45px;
  line-height: 1.25;
}
.v6-hero-guide {
  margin: 0 0 12px;
  max-width: 560px;
  font-size: 12.5px;
  line-height: 1.55;
  color: rgba(232, 241, 255, .86);
}
.v6-hero-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.v6-hero-code-input {
  width: 100%;
  height: 46px;
  font-size: 16.5px;
  font-weight: 640;
  font-family: Consolas, "JetBrains Mono", monospace;
  letter-spacing: 0.8px;
  background: rgba(8, 22, 54, .36) !important;
  color: #ffffff !important;
  border: 1px solid rgba(255, 255, 255, .28) !important;
  border-radius: 12px;
  padding: 0 60px 0 16px;
}
.v6-hero-code-input::placeholder,
.v6-hero-pwd-input::placeholder {
  color: rgba(226, 236, 255, .64);
  font-family: var(--font);
  font-weight: 400;
  font-size: 13.5px;
  letter-spacing: 0;
}
.v6-hero-code-input:focus,
.v6-hero-pwd-input:focus {
  border-color: rgba(255, 255, 255, .56) !important;
  box-shadow: 0 0 0 3px rgba(255, 255, 255, .14) !important;
}
.v6-hero-pwd-row {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.v6-hero-pwd-wrap {
  position: relative;
  flex: 1;
  min-width: 200px;
  display: flex;
  align-items: center;
}
.v6-hero-pwd-input {
  width: 100%;
  height: 42px;
  background: rgba(8, 22, 54, .28) !important;
  color: #ffffff !important;
  border: 1px solid rgba(255, 255, 255, .24) !important;
  border-radius: 11px;
  padding: 0 42px 0 14px;
}
.v6-hero-eye-btn {
  position: absolute;
  right: 6px;
  width: 32px;
  height: 32px;
  border-radius: 8px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: rgba(235, 244, 255, .82);
}
.v6-hero-eye-btn:hover {
  background: rgba(255, 255, 255, .16);
  color: #ffffff;
}
.v6-hero-connect-btn {
  height: 42px;
  padding: 0 22px;
  background: #ffffff !important;
  color: #17305a !important;
  border: 0 !important;
  border-radius: 11px;
  font-weight: 650;
  box-shadow: 0 8px 22px rgba(3, 28, 73, .34) !important;
}
.v6-hero-connect-btn:hover:not(:disabled) {
  background: #f0f5ff !important;
  color: #102a5c !important;
}
.v6-hero-remember {
  display: inline-flex;
  align-items: center;
  align-self: flex-start;
  gap: 6px;
  font-size: 12px;
  color: rgba(235, 244, 255, .86);
  cursor: pointer;
  user-select: none;
}
.v6-hero-remember input {
  margin: 0;
  accent-color: #ffffff;
}

/* My Devices section head, count pill, empty state & glossy cards */
.pl-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin: 4px 0 12px;
}
.pl-section-title {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}
.pl-section-title h3 {
  font-size: 15.5px;
  font-weight: 650;
}
.v6-count {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 22px;
  height: 20px;
  padding: 0 7px;
  border-radius: 999px;
  background: var(--soft);
  color: var(--sub);
  font-size: 12px;
  font-weight: 620;
}
.v6-section-tip {
  min-width: 0;
  font-size: 12px;
  color: var(--mute);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.v6-dev-empty {
  grid-column: 1 / -1;
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 18px 20px;
  border-radius: 15px;
  border: 1px dashed var(--line);
  background: var(--paper);
}
.v6-dev-empty-icon {
  width: 42px;
  height: 42px;
  border-radius: 12px;
  background: var(--tint);
  color: var(--blue);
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
  color: var(--text);
}
.v6-dev-empty-copy small {
  font-size: 12px;
  line-height: 1.5;
  color: var(--sub);
}
.pl-host-card {
  transition: transform .16s var(--ease), border-color .16s ease, box-shadow .16s ease;
}
.pl-host-card:hover {
  transform: translateY(-1px);
  border-color: rgba(50, 97, 231, .45);
  box-shadow: 0 10px 24px rgba(18, 40, 88, .12);
}
#piulink-app[data-theme="dark"] .pl-host-card:hover {
  border-color: rgba(148, 183, 255, .45);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, .06), 0 12px 26px rgba(2, 6, 16, .38);
}
.v6-dev-head {
  display: flex;
  align-items: center;
  gap: 12px;
}
.v6-dev-thumb {
  width: 36px;
  height: 36px;
  border-radius: 10px;
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: #ffffff;
  background: linear-gradient(140deg, #3261e7 0%, #7aa5ff 100%);
  box-shadow: 0 4px 12px rgba(50, 97, 231, .30), inset 0 1px 0 rgba(255, 255, 255, .28);
}
.v6-dev-meta {
  flex: 1;
  min-width: 0;
}
.v6-dev-meta strong {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* Role ② Local Host Card on Home */
.v6-host-home-card {
  padding: 20px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.v6-host-home-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.v6-host-home-head h2 {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 16px;
  font-weight: 660;
}
.v6-host-hint {
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--sub);
  margin-top: -4px;
}
.v6-host-cred-stack {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.v6-cred-tile {
  position: relative;
  padding: 8px 10px 8px 16px;
  border-radius: 12px;
  background: var(--soft);
  border: 1px solid var(--line);
  overflow: hidden;
}
.v6-cred-tile::before {
  content: "";
  position: absolute;
  left: 0;
  top: 10px;
  bottom: 10px;
  width: 3px;
  border-radius: 0 3px 3px 0;
  background: linear-gradient(180deg, #6b96ff, #3261e7);
}
.v6-cred-label {
  display: block;
  font-size: 11.5px;
  color: var(--mute);
  margin-bottom: 2px;
}
.v6-cred-main {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.v6-cred-val {
  font-family: Consolas, "JetBrains Mono", monospace;
  font-weight: 700;
  font-size: 18px;
  letter-spacing: 1px;
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.v6-cred-val.is-primary {
  font-size: 20px;
  color: var(--blue);
}
.v6-cred-val.is-masked {
  font-size: 16px;
  letter-spacing: 3px;
  color: var(--sub);
}
.v6-cred-acts {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
.v6-icon-btn {
  width: 28px;
  height: 28px;
  border-radius: 7px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--sub);
}
.v6-icon-btn:hover {
  background: var(--hover);
  color: var(--blue);
}
.v6-host-meta-rows {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 2px 2px;
}
.v6-host-meta-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 12.5px;
}
.v6-host-mini-select {
  width: auto;
  min-width: 112px;
  padding: 4px 26px 4px 10px !important;
  font-size: 12.5px !important;
  height: 30px;
}
.v6-host-center {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px;
  border-radius: 14px;
  border: 1px solid var(--line);
  background: linear-gradient(135deg, rgba(50, 97, 231, .10), rgba(99, 223, 182, .05));
}
.v6-host-art-box {
  width: 56px;
  height: 56px;
  border-radius: 12px;
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: var(--paper);
  color: var(--blue);
  border: 1px solid var(--line);
  box-shadow: 0 4px 12px rgba(22, 44, 83, .08);
}
.v6-host-art-box svg {
  width: 28px;
  height: 28px;
}
.v6-host-center-copy {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.v6-host-center-copy strong {
  font-size: 13.5px;
  font-weight: 650;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.v6-host-status-line {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--sub);
}
.v6-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--mute);
  flex: none;
}
.v6-dot.is-ok {
  background: var(--live);
}
.v6-dot.is-warn {
  background: var(--warn);
}
.v6-host-scan-tip {
  font-size: 11.5px;
  color: var(--mute);
  line-height: 1.4;
}
.v6-host-actions {
  display: flex;
  gap: 8px;
}
.v6-host-copy-btn {
  width: 100%;
  background: linear-gradient(135deg, #4272f2, #3261e7) !important;
  color: #ffffff !important;
  border: none !important;
  box-shadow: 0 6px 16px rgba(50, 97, 231, .28) !important;
}
.v6-host-copy-btn:hover:not(:disabled) {
  background: linear-gradient(135deg, #3261e7, #244ece) !important;
}
.v6-host-center-link {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  padding: 10px 4px 2px;
  border-top: 1px solid var(--line);
  font-size: 13px;
  color: var(--text);
}
.v6-host-center-link:hover {
  color: var(--blue);
}
.v6-host-center-link-left {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-weight: 580;
}
.v6-host-center-link-right {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--sub);
}

/* Settings: scope hint, active states, accent section bars, collapsible advanced, sticky save bar */
.set-top {
  margin-bottom: 14px;
}
.v6-scope-hint {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 0 0 22px;
  padding: 10px 14px;
  border-radius: 12px;
  background: linear-gradient(90deg, rgba(50, 97, 231, .14), rgba(50, 97, 231, .04));
  border: 1px solid rgba(50, 97, 231, .22);
  color: var(--text);
  font-size: 12.5px;
  line-height: 1.55;
}
.v6-scope-hint svg {
  flex: none;
  margin-top: 2px;
  color: var(--blue);
}
.roleseg button.on,
.roleseg button.active {
  background: var(--tint);
  color: var(--blue);
  box-shadow: inset 0 0 0 1px rgba(50, 97, 231, .30), 0 2px 6px rgba(20, 40, 90, .08);
}
.subtabs button.on,
.subtabs button.active {
  box-shadow: inset 0 0 0 1px rgba(50, 97, 231, .24);
}
.sec-meta {
  position: sticky;
  top: 14px;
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
.v6-collapse-wrap {
  padding: 0 !important;
}
.v6-collapse-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 13px 0;
  text-align: left;
  white-space: normal;
}
.v6-collapse-chev {
  color: var(--sub);
  display: inline-flex;
  transition: transform .18s var(--ease);
}
.v6-collapse-row[aria-expanded="true"] .v6-collapse-chev {
  transform: rotate(180deg);
}
.v6-collapse-body {
  border-top: 1px dashed var(--line);
}
.v6-collapse-body[hidden] {
  display: none;
}
.v6-sticky-foot {
  position: sticky;
  bottom: 0;
  z-index: 10;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  margin-top: 22px;
  padding: 12px 18px;
  border: 1px solid var(--line);
  border-radius: 14px;
  background: var(--glass);
  backdrop-filter: blur(12px);
  box-shadow: 0 -6px 18px rgba(8, 14, 28, .08), 0 8px 22px rgba(8, 14, 28, .08);
}
.v6-foot-note {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
  color: var(--sub);
}
.v6-foot-note svg {
  flex: none;
  color: var(--live);
}

/* Inline password eye wrapper (Local Host settings) */
.v6-inline-pwd-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.v6-inline-eye-btn {
  position: absolute;
  right: 4px;
  width: 28px;
  height: 28px;
  border-radius: 7px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--sub);
}
.v6-inline-eye-btn:hover {
  background: var(--hover);
  color: var(--blue);
}

/* In-stream control panel grouped layout (Spec C) */
.v6-stream-panel {
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--line);
  display: flex;
  flex-direction: column;
  gap: 12px;
  color: var(--text);
}
.v6-ctrl-group {
  background: var(--paper);
  border: 1px solid var(--line);
  border-radius: 12px;
  padding: 10px 12px;
}
.v6-ctrl-group-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 8px;
}
.v6-ctrl-group-title {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
  font-weight: 650;
  color: var(--text);
}
.v6-ctrl-group-title::before {
  content: "";
  width: 3px;
  height: 12px;
  border-radius: 2px;
  background: linear-gradient(180deg, #6b96ff, #3261e7);
}
.v6-ctrl-tiles {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
}
.v6-ctrl-tile {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
  padding: 10px 6px;
  border-radius: 10px;
  border: 1px solid var(--line);
  background: var(--soft);
  color: var(--text);
  font-size: 12px;
  font-weight: 560;
  cursor: pointer;
  transition: background-color .15s, border-color .15s, color .15s;
}
.v6-ctrl-tile:hover {
  background: var(--hover);
  border-color: rgba(50, 97, 231, .35);
}
.v6-ctrl-tile.p-primary,
.v6-ctrl-tile.is-on {
  background: var(--tint);
  border-color: var(--blue);
  color: var(--blue);
}
.v6-ctrl-tile-ico {
  font-size: 16px;
  line-height: 1;
}
.v6-sr-check {
  position: absolute;
  opacity: 0;
  pointer-events: none;
  width: 1px;
  height: 1px;
}
.v6-ctrl-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.v6-ctrl-row-label {
  font-size: 12.5px;
  color: var(--sub);
}
.v6-ctrl-foot {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}

@media (max-width: 920px) {
  .pl-home-top {
    grid-template-columns: 1fr;
  }
  .sec-meta {
    position: static;
  }
  .v6-section-tip {
    display: none;
  }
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
