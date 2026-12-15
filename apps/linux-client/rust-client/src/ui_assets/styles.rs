pub(super) const LINUX_SHELL_CSS: &str = r#"
@keyframes pl-spin { to { transform: rotate(360deg); } }
.pl-spinner {
  width: 15px; height: 15px; flex-shrink: 0;
  border: 2px solid currentColor; border-right-color: transparent;
  border-radius: 50%; display: inline-block;
  animation: pl-spin 0.75s linear infinite;
}
.pl-status-pill {
  display: flex; align-items: center; gap: 9px;
  padding: 10px 12px; border-radius: 12px;
  background: var(--piu-glass-soft, rgba(59,130,246,0.10));
  border: 1px solid var(--piu-glass-edge, rgba(59,130,246,0.22));
  font-size: 13px; color: var(--ink, #141923);
}
* { box-sizing: border-box; }
html, body {
  margin: 0; padding: 0; height: 100%;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans CJK SC", sans-serif;
  background: var(--bg, #f4f6f9);
  color: var(--ink, #141923);
}
.pl-shell { display: flex; height: 100vh; overflow: hidden; }
.pl-sidebar {
  width: 224px; flex-shrink: 0; display: flex; flex-direction: column;
  padding: 18px 14px; gap: 14px;
  background: var(--glass-l1, rgba(255,255,255,0.68));
  border-right: 1px solid var(--border, rgba(20,25,35,0.1));
  backdrop-filter: blur(20px);
}
.pl-brand { display: flex; align-items: center; gap: 10px; padding: 4px 6px 10px; }
.pl-brand-title { font-weight: 700; font-size: 16px; letter-spacing: -0.02em; }
.pl-brand-sub { font-size: 11px; opacity: 0.65; }
.pl-nav { display: flex; flex-direction: column; gap: 4px; flex: 1; }
.pl-nav-btn {
  display: flex; align-items: center; gap: 10px; width: 100%;
  border: 0; background: transparent; color: inherit; cursor: pointer;
  padding: 9px 12px; border-radius: 10px; font-size: 13.5px; text-align: left;
  transition: background 140ms ease;
}
.pl-nav-btn:hover { background: var(--glass-l2, rgba(128,140,160,0.12)); }
.pl-nav-btn.active { background: var(--accent-soft, rgba(46,125,255,0.16)); font-weight: 600; }
.pl-sidebar-foot { display: flex; gap: 8px; }
.pl-main { flex: 1; overflow-y: auto; padding: 24px 28px; position: relative; }
.pl-tab { display: none; }
.pl-tab.active { display: block; }
.pl-header { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; margin-bottom: 18px; }
.pl-header h1 { margin: 0 0 4px; font-size: 22px; }
.pl-muted { opacity: 0.7; font-size: 13px; }
.pl-actions { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
.pl-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 14px; }
.pl-card {
  background: var(--glass-l2, rgba(255,255,255,0.72));
  border: 1px solid var(--border, rgba(20,25,35,0.1));
  border-radius: 14px; padding: 16px;
}
.pl-banner { display: flex; align-items: center; justify-content: space-between; gap: 14px; margin-bottom: 8px; }
.pl-row-between { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
.pl-row-gap { display: flex; gap: 8px; align-items: center; }
.pl-chips { display: flex; gap: 8px; flex-wrap: wrap; margin-top: 8px; }
.pl-badge {
  display: inline-flex; align-items: center; gap: 6px; padding: 3px 9px;
  border-radius: 999px; font-size: 12px; background: rgba(128,140,160,0.16);
}
.pl-badge.ok { background: rgba(24,160,88,0.18); color: #18a058; }
.pl-badge.warn { background: rgba(240,160,32,0.2); color: #c77c00; }
.pl-x { border: 0; background: transparent; color: inherit; cursor: pointer; font-weight: 700; }
.p-btn {
  border: 1px solid var(--border, rgba(20,25,35,0.14)); border-radius: 10px;
  padding: 8px 14px; font-size: 13px; cursor: pointer; background: var(--glass-l3, rgba(255,255,255,0.8)); color: inherit;
}
.p-btn.p-primary { background: var(--accent, #2e7dff); color: #fff; border-color: transparent; }
.pl-mini-btn { padding: 5px 10px; font-size: 12px; }
.pl-input {
  width: 100%; padding: 8px 10px; border-radius: 9px;
  border: 1px solid var(--border, rgba(20,25,35,0.16));
  background: var(--glass-l1, rgba(255,255,255,0.65)); color: inherit; font-size: 13px;
}
.pl-form-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(180px, 1fr)); gap: 10px; }
.pl-form-stack { display: flex; flex-direction: column; gap: 10px; }
.pl-detail-cols { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; margin-top: 12px; }
.pl-list { display: flex; flex-direction: column; gap: 8px; }
.pl-list-row { padding: 8px 10px; border-radius: 9px; background: rgba(128,140,160,0.08); font-size: 13px; }
.pl-pre {
  margin: 12px 0 0; padding: 12px; border-radius: 10px; overflow-x: auto;
  background: rgba(15,20,30,0.08); font-size: 12px; line-height: 1.45;
}
.pl-modal {
  position: fixed; inset: 0; background: rgba(10,15,25,0.45);
  display: flex; align-items: center; justify-content: center; z-index: 40;
}
.pl-modal-card { width: min(440px, 92vw); }
.pl-toast {
  position: fixed; right: 20px; bottom: 20px; padding: 10px 14px; border-radius: 10px;
  background: #1a2232; color: #fff; font-size: 13px; opacity: 0; pointer-events: none;
  transition: opacity 180ms ease; z-index: 60;
}
.pl-toast.show { opacity: 1; }
.pl-toast.error { background: #c53030; }
"#;
