//! Shared Matte Glass UI renderer & bundle exporter for the unified PiuLink Linux Integrated Suite.

use anyhow::{Context, Result};
use piulink_matte_ui::{
    catalog, full_theme_css, icon_svg, piulink_mark_svg, resolve_language, supported_languages,
    IconKind, PIULINK_THEME_CSS, REQUIRED_CSS_TOKENS,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiBundleManifest {
    pub output_dir: PathBuf,
    pub language: String,
    pub theme: String,
    pub files: Vec<String>,
    pub css_token_count: usize,
    pub language_count: usize,
}

/// Returns the combined Matte Glass CSS (shared tokens + motion + Linux unified shell layout).
pub fn app_stylesheet() -> String {
    format!("{}\n{}", full_theme_css(), LINUX_SHELL_CSS)
}

/// Renders the unified Matte Glass SPA HTML page.
/// When `ipc_token` is `Some(tok)`, the page talks to the live loopback Rust IPC server.
pub fn render_app_html(
    language_tag: &str,
    theme: &str,
    ipc_token: Option<&str>,
    smoke_mode: bool,
    verify_all_buttons: bool,
) -> String {
    let resolved_lang = resolve_language(language_tag);
    let theme_mode = if theme.eq_ignore_ascii_case("dark") {
        "dark"
    } else {
        "light"
    };
    let is_zh = resolved_lang.code.starts_with("zh");
    let mark_svg = piulink_mark_svg(28, "piulink-mark");
    let icon_devices = icon_svg(IconKind::Monitor, 18, "p-icon", false);
    let icon_host = icon_svg(IconKind::Shield, 18, "p-icon", false);
    let icon_ssh = icon_svg(IconKind::Terminal, 18, "p-icon", false);
    let icon_files = icon_svg(IconKind::Folder, 18, "p-icon", false);
    let icon_settings = icon_svg(IconKind::Settings2, 18, "p-icon", false);
    let icon_diag = icon_svg(IconKind::Radar, 18, "p-icon", false);

    let auth_connect_label = if is_zh {
        "授权并连接"
    } else {
        "Authorize &amp; Connect"
    };
    let token_js = serde_json::to_string(&ipc_token.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let lang_js = serde_json::to_string(&resolved_lang.code).unwrap_or_else(|_| "\"zh-CN\"".into());
    let theme_js = serde_json::to_string(theme_mode).unwrap_or_else(|_| "\"light\"".into());
    let css_link = if ipc_token.is_some() {
        "/theme.css"
    } else {
        "./theme.css"
    };

    format!(
        r#"<!doctype html>
<html lang="{lang}" data-theme="{theme_mode}">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>PiuLink — Linux Integrated Suite</title>
  <link rel="stylesheet" href="{css_link}" />
</head>
<body>
  <div id="piulink-app" class="pl-shell" data-theme="{theme_mode}">
    <aside class="pl-sidebar">
      <div class="pl-brand">
        {mark_svg}
        <div>
          <div class="pl-brand-title">PiuLink</div>
          <div class="pl-brand-sub" data-i18n="suiteSubtitle">Linux 整合端</div>
        </div>
      </div>
      <nav class="pl-nav" role="tablist">
        <button class="pl-nav-btn active" data-tab="devices">{icon_devices}<span data-i18n="navDevices">我的设备</span></button>
        <button class="pl-nav-btn" data-tab="local-host">{icon_host}<span data-i18n="navLocalHost">本机被控端</span></button>
        <button class="pl-nav-btn" data-tab="ssh">{icon_ssh}<span data-i18n="navSsh">SSH 终端</span></button>
        <button class="pl-nav-btn" data-tab="files">{icon_files}<span data-i18n="navFiles">文件传输</span></button>
        <button class="pl-nav-btn" data-tab="settings">{icon_settings}<span data-i18n="navSettings">设置</span></button>
        <button class="pl-nav-btn" data-tab="diagnostics">{icon_diag}<span data-i18n="navDiag">诊断与更新</span></button>
      </nav>
      <div class="pl-sidebar-foot">
        <button id="btn-toggle-theme" class="p-btn pl-mini-btn" type="button" data-i18n="toggleTheme">切换主题</button>
        <button id="btn-toggle-lang" class="p-btn pl-mini-btn" type="button">中 / EN</button>
      </div>
    </aside>

    <main class="pl-main">
      <div id="pl-toast" class="pl-toast" role="status" aria-live="polite"></div>

      <!-- TAB: DEVICES -->
      <section id="tab-devices" class="pl-tab active">
        <header class="pl-header">
          <div>
            <h1 data-i18n="devicesTitle">我的设备</h1>
            <p class="pl-muted" data-i18n="devicesSub">管理远程 PiuLink 主机、邀请链接 P2P 直连、屏幕与多窗口串流</p>
          </div>
          <div class="pl-actions">
            <button id="btn-open-invite" class="p-btn" type="button" data-i18n="pasteInvite">粘贴邀请链接</button>
            <button id="btn-open-add-host" class="p-btn p-primary" type="button" data-i18n="addHost">+ 添加主机</button>
          </div>
        </header>

        <section id="first-time-access" class="pl-card pl-banner">
          <div>
            <strong data-i18n="firstTimeTitle">首次连接设备</strong>
            <div class="pl-muted" data-i18n="firstTimeHint">未授权主机需先完成设备指纹验证与授权，再拉取远程应用列表。</div>
          </div>
          <button type="button" data-act="authorize-and-connect" class="p-btn p-primary">{auth_connect_label}</button>
        </section>
        <p id="piulink-auth-status" role="status" aria-live="polite" class="pl-muted" style="margin:6px 0 12px;"></p>

        <div id="active-sessions-bar" class="pl-card" style="display:none;margin-bottom:14px;">
          <div class="pl-row-between">
            <strong data-i18n="activeStreams">运行中的串流窗口</strong>
            <button id="btn-refresh-sessions" class="p-btn pl-mini-btn" type="button" data-i18n="refresh">刷新</button>
          </div>
          <div id="active-sessions-list" class="pl-chips"></div>
        </div>

        <div id="hosts-grid" class="pl-grid"></div>

        <div id="host-detail-panel" class="pl-card" style="display:none;margin-top:16px;">
          <div class="pl-row-between">
            <h2 id="detail-host-title">Host</h2>
            <button id="btn-close-detail" class="p-btn pl-mini-btn" type="button">×</button>
          </div>
          <div class="pl-detail-cols">
            <div>
              <h3 data-i18n="remoteApps">远程应用</h3>
              <div id="detail-apps-list" class="pl-list"></div>
            </div>
            <div>
              <h3 data-i18n="remoteDisplays">可用屏幕</h3>
              <div id="detail-displays-list" class="pl-list"></div>
            </div>
          </div>
        </div>
      </section>

      <!-- TAB: LOCAL HOST (Unified Linux Integrated Suite) -->
      <section id="tab-local-host" class="pl-tab">
        <header class="pl-header">
          <div>
            <h1 data-i18n="localHostTitle">本机被控端</h1>
            <p class="pl-muted" data-i18n="localHostSub">Linux 单一整合端内置被控服务：启停、模式切换、远程邀请与设备授权</p>
          </div>
          <div class="pl-actions">
            <button id="btn-lh-refresh" class="p-btn" type="button" data-i18n="refresh">刷新状态</button>
            <button id="btn-lh-start" class="p-btn p-primary" type="button" data-i18n="startHost">启动被控端</button>
            <button id="btn-lh-stop" class="p-btn" type="button" data-i18n="stopHost">停止</button>
          </div>
        </header>

        <div class="pl-grid">
          <div class="pl-card">
            <h3 data-i18n="hostServiceStatus">服务与会话模式</h3>
            <div id="lh-status-badges" class="pl-chips" style="margin:10px 0;"></div>
            <div class="pl-actions" style="margin-top:10px;">
              <button class="p-btn pl-mini-btn" data-lh-mode="desktop" type="button">Desktop</button>
              <button class="p-btn pl-mini-btn" data-lh-mode="niri" type="button">Niri</button>
              <button class="p-btn pl-mini-btn" data-lh-mode="headless" type="button">Headless</button>
            </div>
          </div>

          <div class="pl-card">
            <h3 data-i18n="hostInviteCard">远程邀请链接 (P2P)</h3>
            <input id="lh-invite-url" class="pl-input" type="text" readonly placeholder="尚未开启邀请链接" />
            <div class="pl-actions" style="margin-top:10px;">
              <button id="btn-lh-invite-enable" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="enableInvite">开启邀请</button>
              <button id="btn-lh-invite-rotate" class="p-btn pl-mini-btn" type="button" data-i18n="rotateInvite">轮换</button>
              <button id="btn-lh-invite-disable" class="p-btn pl-mini-btn" type="button" data-i18n="disableInvite">关闭</button>
              <button id="btn-lh-invite-copy" class="p-btn pl-mini-btn" type="button" data-i18n="copy">复制</button>
            </div>
          </div>

          <div class="pl-card">
            <h3 data-i18n="accessPasswordCard">连接访问密码 (Windows/Android 对齐)</h3>
            <p class="pl-muted" style="margin:4px 0 10px;" data-i18n="accessPasswordHint">远程设备首次连接通过 TCP 48011 Marker 0x01 证书+访问密码授权（已停用 4 位 PIN）。</p>
            <div class="pl-row-gap">
              <input id="lh-access-pw-input" class="pl-input" type="password" placeholder="输入访问密码" />
              <button id="btn-lh-pw-set" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="setPassword">保存密码</button>
              <button id="btn-lh-pw-clear" class="p-btn pl-mini-btn" type="button" data-i18n="clearPassword">清除</button>
            </div>
            <h4 style="margin-top:14px;" data-i18n="pendingApprovalsTitle">待确认设备连接</h4>
            <div id="lh-approvals-pending" class="pl-list"></div>
            <h4 style="margin-top:14px;" data-i18n="pairedPeersTitle">已连接设备</h4>
            <div id="lh-peers-list" class="pl-list"></div>
            <h4 style="margin-top:14px;" data-i18n="sshPendingTitle">待批准 SSH 请求</h4>
            <div id="lh-ssh-pending" class="pl-list"></div>
          </div>
        </div>
      </section>

      <!-- TAB: SSH -->
      <section id="tab-ssh" class="pl-tab">
        <header class="pl-header">
          <div>
            <h1 data-i18n="sshTitle">SSH 终端与文件浏览</h1>
            <p class="pl-muted" data-i18n="sshSub">管理 SSH 配置并执行远程命令或列出目录</p>
          </div>
        </header>
        <div class="pl-card" style="margin-bottom:14px;">
          <div class="pl-form-grid">
            <input id="ssh-name" class="pl-input" placeholder="名称 (如 Workstation)" />
            <input id="ssh-host" class="pl-input" placeholder="主机 IP / 域名" />
            <input id="ssh-user" class="pl-input" placeholder="用户名" />
            <input id="ssh-port" class="pl-input" type="number" value="22" placeholder="端口" />
          </div>
          <div class="pl-actions" style="margin-top:10px;">
            <button id="btn-ssh-save" class="p-btn p-primary" type="button" data-i18n="saveProfile">保存 SSH 配置</button>
          </div>
        </div>
        <div id="ssh-profiles-list" class="pl-grid"></div>
        <div class="pl-card" style="margin-top:14px;">
          <div class="pl-row-gap">
            <select id="ssh-active-profile" class="pl-input"></select>
            <input id="ssh-cmd-input" class="pl-input" value="uname -a" placeholder="输入远程命令..." />
            <button id="btn-ssh-run" class="p-btn p-primary" type="button" data-i18n="runCmd">执行</button>
          </div>
          <pre id="ssh-output" class="pl-pre"></pre>
        </div>
      </section>

      <!-- TAB: FILES -->
      <section id="tab-files" class="pl-tab">
        <header class="pl-header">
          <div>
            <h1 data-i18n="filesTitle">文件传输</h1>
            <p class="pl-muted" data-i18n="filesSub">向已配对主机排队发送文件并追踪 SHA-256 校验与状态</p>
          </div>
          <button id="btn-files-clear" class="p-btn" type="button" data-i18n="clearFinished">清理已完成</button>
        </header>
        <div class="pl-card" style="margin-bottom:14px;">
          <div class="pl-row-gap">
            <select id="file-target-host" class="pl-input"></select>
            <input id="file-local-path" class="pl-input" placeholder="/home/user/example.zip" />
            <button id="btn-file-enqueue" class="p-btn p-primary" type="button" data-i18n="enqueueFile">加入队列</button>
          </div>
        </div>
        <div id="files-queue-list" class="pl-list"></div>
      </section>

      <!-- TAB: SETTINGS -->
      <section id="tab-settings" class="pl-tab">
        <header class="pl-header">
          <div>
            <h1 data-i18n="settingsTitle">设置</h1>
            <p class="pl-muted" data-i18n="settingsSub">配置打洞服务器及默认分辨率、帧率、码率、编码格式与剪贴板同步</p>
          </div>
          <button id="btn-prefs-save" class="p-btn p-primary" type="button" data-i18n="saveSettings">保存串流设置</button>
        </header>

        <div id="rendezvous-servers-card" class="pl-card" style="margin-bottom:16px;">
          <div class="pl-row-between" style="margin-bottom:8px;">
            <div>
              <h3 data-i18n="rendezvousTitle" style="margin:0;">打洞服务器（支持多个，每行一个，并发优先取最快）</h3>
              <p class="pl-muted" style="margin:4px 0 0;" data-i18n="rendezvousHint">客户端解析/打洞与本机被控端发布将同时并发连接以下服务器，谁先通就用谁。</p>
            </div>
          </div>
          <textarea id="rendezvous-servers-input" class="pl-input" rows="4" style="width:100%;font-family:monospace;resize:vertical;" placeholder="https://47.93.41.226:8443/piulink/&#10;https://atipiu.org:8443/piulink/"></textarea>
          <div class="pl-actions" style="margin-top:10px;justify-content:flex-end;">
            <button id="btn-rendezvous-reset" class="p-btn" type="button" data-i18n="rendezvousReset">恢复默认</button>
            <button id="btn-rendezvous-save" class="p-btn p-primary" type="button" data-i18n="rendezvousSave">保存</button>
          </div>
        </div>

        <div class="pl-card">
          <div class="pl-form-grid">
            <label>Width <input id="pref-width" class="pl-input" type="number" value="1920" /></label>
            <label>Height <input id="pref-height" class="pl-input" type="number" value="1080" /></label>
            <label>FPS <input id="pref-fps" class="pl-input" type="number" value="60" /></label>
            <label>Bitrate (kbps) <input id="pref-bitrate" class="pl-input" type="number" value="20000" /></label>
            <label>Codec
              <select id="pref-codec" class="pl-input">
                <option value="auto">Auto</option>
                <option value="h264">H.264</option>
                <option value="hevc">HEVC (H.265)</option>
                <option value="av1">AV1</option>
              </select>
            </label>
            <label>Audio
              <select id="pref-audio" class="pl-input">
                <option value="stereo">Stereo</option>
                <option value="surround51">5.1 Surround</option>
                <option value="surround71">7.1 Surround</option>
              </select>
            </label>
            <label>Pacing
              <select id="pref-pacing" class="pl-input">
                <option value="balanced">Balanced</option>
                <option value="lowest_latency">Lowest Latency</option>
                <option value="smoothest_video">Smoothest Video</option>
              </select>
            </label>
            <label style="display:flex;align-items:center;gap:8px;padding-top:20px;">
              <input id="pref-hdr" type="checkbox" /> HDR
            </label>
          </div>
        </div>
      </section>

      <!-- TAB: DIAGNOSTICS -->
      <section id="tab-diagnostics" class="pl-tab">
        <header class="pl-header">
          <div>
            <h1 data-i18n="diagTitle">诊断与更新</h1>
            <p class="pl-muted" data-i18n="diagSub">检查本机 Wayland/X11、播放器、被控端组件与版本信息</p>
          </div>
          <button id="btn-diag-refresh" class="p-btn p-primary" type="button" data-i18n="refresh">刷新诊断</button>
        </header>
        <div class="pl-card">
          <pre id="diag-json" class="pl-pre">Loading...</pre>
          <p class="pl-muted" style="margin-top:10px;">
            Official Releases: <code>https://blog.atipiu.org/piulink/</code>
          </p>
        </div>
      </section>
    </main>
  </div>

  <!-- MODAL: ADD HOST -->
  <div id="modal-add-host" class="pl-modal" style="display:none;">
    <div class="pl-modal-card pl-card">
      <h2 data-i18n="addHostTitle">添加远程主机</h2>
      <div class="pl-form-stack">
        <input id="host-name" class="pl-input" placeholder="主机名称 (如 My-Desktop)" />
        <input id="host-address" class="pl-input" placeholder="IP 或域名 (如 192.168.1.50)" />
        <input id="host-port" class="pl-input" type="number" value="48989" placeholder="HTTP 端口 (默认 48989)" />
        <input id="host-mac" class="pl-input" placeholder="MAC 地址 (可选，用于 WoL)" />
      </div>
      <div id="add-host-status" class="pl-status-pill" style="display:none;margin-top:10px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <span id="add-host-status-text">正在保存主机…</span>
      </div>
      <div class="pl-actions" style="margin-top:14px;justify-content:flex-end;">
        <button id="btn-cancel-add-host" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-add-host" class="p-btn p-primary" type="button" data-i18n="save">保存</button>
      </div>
    </div>
  </div>

  <!-- MODAL: INVITE LINK -->
  <div id="modal-invite" class="pl-modal" style="display:none;">
    <div class="pl-modal-card pl-card">
      <h2 data-i18n="pasteInviteTitle">解析并保存邀请链接 (P2P)</h2>
      <div class="pl-form-stack">
        <input id="invite-name" class="pl-input" placeholder="设备备注名 (可选)" />
        <textarea id="invite-url" class="pl-input" rows="3" placeholder="https://atipiu.org:8443/piulink/join#..."></textarea>
      </div>
      <div id="invite-status" class="pl-status-pill" style="display:none;margin-top:10px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <span id="invite-status-text">正在解析邀请链接…</span>
      </div>
      <div class="pl-actions" style="margin-top:14px;justify-content:flex-end;">
        <button id="btn-cancel-invite" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-invite" class="p-btn p-primary" type="button" data-i18n="parseAndSave">解析并添加</button>
      </div>
    </div>
  </div>

  <!-- MODAL: UNIFIED WAITING + PASSWORD DEVICE ACCESS AUTHORIZATION (NO PIN) -->
  <div id="modal-authorize" class="pl-modal" style="display:none;">
    <div class="pl-modal-card pl-card">
      <h2 data-i18n="authModalTitle">主机连接授权</h2>
      <div id="auth-waiting-banner" class="pl-status-pill" style="margin:8px 0 10px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <strong id="auth-waiting-title" data-i18n="authWaitingTitle">正在等待主机确认…</strong>
      </div>
      <p id="auth-modal-hint" class="pl-muted" style="margin:6px 0 12px;">正在等待主机确认，也可以直接输入连接密码完成授权（连续错误 3 次将中止连接）。</p>
      <div class="pl-form-stack">
        <input id="auth-password-input" class="pl-input" type="password" placeholder="输入连接密码" />
      </div>
      <div class="pl-actions" style="margin-top:14px;justify-content:flex-end;">
        <button id="btn-cancel-auth" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-auth-password" class="p-btn p-primary" type="button" data-i18n="authorizeBtn">验证并授权</button>
      </div>
    </div>
  </div>

  <script>
  (function () {{
    const TOKEN = {token_js};
    const SMOKE = {smoke_js};
    const VERIFY_ALL_BUTTONS = {verify_buttons_js};
    let CURRENT_LANG = {lang_js};
    let CURRENT_THEME = {theme_js};
    let HOSTS = [];
    let SELECTED_HOST = null;
    let PENDING_AUTH_UUID = null;
    let AUTH_WRONG_PW_ATTEMPTS = 0;
    let AUTH_FLOW_GEN = 0;
    let AUTH_WAIT_ABORT = null;
    const MAX_AUTH_PW_ATTEMPTS = 3;

    const I18N = {{
      'zh-CN': {{
        suiteSubtitle: 'Linux 整合端',
        navDevices: '我的设备',
        navLocalHost: '本机被控端',
        navSsh: 'SSH 终端',
        navFiles: '文件传输',
        navSettings: '设置',
        navDiag: '诊断与更新',
        toggleTheme: '切换主题',
        devicesTitle: '我的设备',
        devicesSub: '管理远程 PiuLink 主机、邀请链接 P2P 直连、屏幕与多窗口串流',
        pasteInvite: '粘贴邀请链接',
        addHost: '+ 添加主机',
        firstTimeTitle: '首次连接设备',
        firstTimeHint: '未授权主机需先完成设备指纹验证与授权，再拉取远程应用列表。',
        activeStreams: '运行中的串流窗口',
        refresh: '刷新',
        remoteApps: '远程应用',
        remoteDisplays: '可用屏幕',
        localHostTitle: '本机被控端',
        localHostSub: 'Linux 单一整合端内置被控服务：启停、模式切换、远程邀请与设备授权',
        startHost: '启动被控端',
        stopHost: '停止',
        hostServiceStatus: '服务与会话模式',
        hostInviteCard: '远程邀请链接 (P2P)',
        enableInvite: '开启邀请',
        rotateInvite: '轮换',
        disableInvite: '关闭',
        copy: '复制',
        accessPasswordCard: '连接访问密码 (Windows/Android 对齐)',
        accessPasswordHint: '远程设备首次连接通过 TCP 48011 Marker 0x01 证书+访问密码授权（已停用 4 位 PIN）。',
        setPassword: '保存密码',
        clearPassword: '清除',
        authModalTitle: '主机连接授权',
        authWaitingTitle: '正在等待主机确认…',
        authorizeBtn: '验证并授权',
        pendingApprovalsTitle: '待确认设备连接',
        pairedPeersTitle: '已连接设备',
        sshPendingTitle: '待批准 SSH 请求',
        sshTitle: 'SSH 终端与文件浏览',
        sshSub: '管理 SSH 配置并执行远程命令或列出目录',
        saveProfile: '保存 SSH 配置',
        runCmd: '执行',
        filesTitle: '文件传输',
        filesSub: '向已配对主机排队发送文件并追踪 SHA-256 校验与状态',
        clearFinished: '清理已完成',
        enqueueFile: '加入队列',
        settingsTitle: '设置',
        settingsSub: '配置打洞服务器及默认分辨率、帧率、码率、编码格式与剪贴板同步',
        saveSettings: '保存串流设置',
        rendezvousTitle: '打洞服务器（支持多个，每行一个，并发优先取最快）',
        rendezvousHint: '客户端解析/打洞与本机被控端发布将同时并发连接以下服务器，谁先通就用谁。',
        rendezvousSave: '保存',
        rendezvousReset: '恢复默认',
        diagTitle: '诊断与更新',
        diagSub: '检查本机 Wayland/X11、播放器、被控端组件与版本信息',
        addHostTitle: '添加远程主机',
        pasteInviteTitle: '解析并保存邀请链接 (P2P)',
        cancel: '取消',
        save: '保存',
        parseAndSave: '解析并添加'
      }},
      'en-US': {{
        suiteSubtitle: 'Linux Integrated Suite',
        navDevices: 'Devices',
        navLocalHost: 'Local Host',
        navSsh: 'SSH Terminal',
        navFiles: 'File Transfer',
        navSettings: 'Settings',
        navDiag: 'Diagnostics',
        toggleTheme: 'Toggle Theme',
        devicesTitle: 'My Devices',
        devicesSub: 'Manage remote PiuLink hosts, P2P invite links, displays, and multi-window streaming',
        pasteInvite: 'Paste Invite',
        addHost: '+ Add Host',
        firstTimeTitle: 'First-Time Access',
        firstTimeHint: 'Authorize a new host via Companion fingerprint probe before fetching apps.',
        activeStreams: 'Active Stream Windows',
        refresh: 'Refresh',
        remoteApps: 'Remote Apps',
        remoteDisplays: 'Displays',
        localHostTitle: 'Local Host',
        localHostSub: 'Built-in Linux Integrated Suite host controls: start/stop, mode, invite & device approval',
        startHost: 'Start Host',
        stopHost: 'Stop',
        hostServiceStatus: 'Service & Session Mode',
        hostInviteCard: 'Remote Invite Link (P2P)',
        enableInvite: 'Enable Invite',
        rotateInvite: 'Rotate',
        disableInvite: 'Disable',
        copy: 'Copy',
        accessPasswordCard: 'Host Access Password (Windows/Android)',
        accessPasswordHint: 'First-time device access uses TCP 48011 Marker 0x01 cert + access password (4-digit PIN disabled).',
        setPassword: 'Save Password',
        clearPassword: 'Clear',
        authModalTitle: 'Host Access Authorization',
        authWaitingTitle: 'Waiting for host approval…',
        authorizeBtn: 'Verify & Authorize',
        pendingApprovalsTitle: 'Pending Device Approvals',
        pairedPeersTitle: 'Paired Devices',
        sshPendingTitle: 'Pending SSH Requests',
        sshTitle: 'SSH Terminal & SFTP',
        sshSub: 'Manage SSH profiles and run remote commands or directory listings',
        saveProfile: 'Save SSH Profile',
        runCmd: 'Run',
        filesTitle: 'File Transfer',
        filesSub: 'Queue local files for paired hosts with SHA-256 verification',
        clearFinished: 'Clear Finished',
        enqueueFile: 'Enqueue',
        settingsTitle: 'Settings',
        settingsSub: 'Configure rendezvous servers, resolution, FPS, bitrate, codec, HDR, and audio',
        saveSettings: 'Save Stream Settings',
        rendezvousTitle: 'Rendezvous Servers (multiple supported, one per line, concurrent race)',
        rendezvousHint: 'Client connect and Local Host publish race all listed servers concurrently and use the fastest.',
        rendezvousSave: 'Save',
        rendezvousReset: 'Restore Defaults',
        diagTitle: 'Diagnostics & Updates',
        diagSub: 'Inspect Wayland/X11 session, player, local host, and version info',
        addHostTitle: 'Add Remote Host',
        pasteInviteTitle: 'Parse & Save Invite Link (P2P)',
        cancel: 'Cancel',
        save: 'Save',
        parseAndSave: 'Parse & Add'
      }}
    }};

    function applyI18n() {{
      const dict = CURRENT_LANG.startsWith('en') ? I18N['en-US'] : I18N['zh-CN'];
      document.documentElement.lang = CURRENT_LANG;
      document.querySelectorAll('[data-i18n]').forEach(el => {{
        const k = el.getAttribute('data-i18n');
        if (dict[k]) el.textContent = dict[k];
      }});
    }}

    function applyTheme(mode) {{
      CURRENT_THEME = mode === 'dark' ? 'dark' : 'light';
      document.documentElement.setAttribute('data-theme', CURRENT_THEME);
      const root = document.getElementById('piulink-app');
      if (root) root.setAttribute('data-theme', CURRENT_THEME);
    }}

    function toast(msg, isError) {{
      const el = document.getElementById('pl-toast');
      if (!el) return;
      el.textContent = msg;
      el.className = 'pl-toast show' + (isError ? ' error' : '');
      clearTimeout(el._t);
      el._t = setTimeout(() => {{ el.className = 'pl-toast'; }}, 3500);
    }}

    async function api(path, body, signal) {{
      if (!TOKEN) {{
        throw new Error('Offline bundle mode');
      }}
      const res = await fetch('/api/' + path, {{
        method: body === undefined ? 'GET' : 'POST',
        headers: {{
          'X-PiuLink-Token': TOKEN,
          'Content-Type': 'application/json'
        }},
        body: body === undefined ? undefined : JSON.stringify(body),
        signal
      }});
      const data = await res.json().catch(() => ({{}}));
      if (!res.ok) {{
        throw new Error(data.error || ('HTTP ' + res.status));
      }}
      return data;
    }}

    // Tab switching
    document.querySelectorAll('.pl-nav-btn').forEach(btn => {{
      btn.addEventListener('click', () => {{
        const tab = btn.getAttribute('data-tab');
        document.querySelectorAll('.pl-nav-btn').forEach(b => b.classList.toggle('active', b === btn));
        document.querySelectorAll('.pl-tab').forEach(s => s.classList.toggle('active', s.id === 'tab-' + tab));
        if (tab === 'local-host') refreshLocalHost();
        if (tab === 'diagnostics') refreshDiagnostics();
        if (tab === 'ssh') refreshSsh();
        if (tab === 'files') refreshFiles();
        if (tab === 'settings') refreshPrefs();
      }});
    }});

    document.getElementById('btn-toggle-theme').addEventListener('click', async () => {{
      applyTheme(CURRENT_THEME === 'dark' ? 'light' : 'dark');
      if (TOKEN) await api('ui-prefs', {{ theme: CURRENT_THEME, language: CURRENT_LANG }}).catch(() => {{}});
    }});

    document.getElementById('btn-toggle-lang').addEventListener('click', async () => {{
      CURRENT_LANG = CURRENT_LANG.startsWith('en') ? 'zh-CN' : 'en-US';
      applyI18n();
      if (TOKEN) await api('ui-prefs', {{ theme: CURRENT_THEME, language: CURRENT_LANG }}).catch(() => {{}});
    }});

    function closeAuthModal() {{
      AUTH_FLOW_GEN += 1;
      PENDING_AUTH_UUID = null;
      AUTH_WRONG_PW_ATTEMPTS = 0;
      if (AUTH_WAIT_ABORT) {{
        try {{ AUTH_WAIT_ABORT.abort(); }} catch (_e) {{}}
        AUTH_WAIT_ABORT = null;
      }}
      document.getElementById('modal-authorize').style.display = 'none';
      document.getElementById('auth-password-input').value = '';
    }}

    async function runAuthorizeHost(uuid, password) {{
      const isZh = CURRENT_LANG.startsWith('zh');
      if (password !== undefined && password !== null) {{
        // Concurrent password verification while approval may be pending
        const gen = AUTH_FLOW_GEN;
        const pwdBtn = document.getElementById('btn-submit-auth-password');
        const origLabel = pwdBtn ? pwdBtn.textContent : '';
        if (pwdBtn) {{
          pwdBtn.disabled = true;
          pwdBtn.textContent = isZh ? '正在验证密码…' : 'Verifying password…';
        }}
        let res;
        try {{
          res = await api('hosts/authorize', {{
            uuid,
            password,
            requestApproval: false
          }});
        }} finally {{
          if (pwdBtn) {{
            pwdBtn.disabled = false;
            pwdBtn.textContent = origLabel;
          }}
        }}
        if (gen !== AUTH_FLOW_GEN) return res;
        if (res.readyForAppList) {{
          closeAuthModal();
          toast((isZh ? '已授权 ' : 'Authorized ') + res.name);
          await refreshHosts();
        }} else if (res.status === 'PasswordRejected') {{
          AUTH_WRONG_PW_ATTEMPTS += 1;
          if (AUTH_WRONG_PW_ATTEMPTS >= MAX_AUTH_PW_ATTEMPTS) {{
            closeAuthModal();
            toast(
              isZh
                ? '连接密码连续错误 3 次，已中止连接。'
                : '3 consecutive wrong passwords — connection aborted.',
              true
            );
          }} else {{
            const left = MAX_AUTH_PW_ATTEMPTS - AUTH_WRONG_PW_ATTEMPTS;
            document.getElementById('auth-modal-hint').textContent = isZh
              ? `连接密码不正确，还可重试 ${{left}} 次（连续错误 3 次将中止连接）。`
              : `Incorrect password (${{left}} attempt(s) left before abort).`;
            document.getElementById('auth-password-input').value = '';
          }}
        }} else if (res.status === 'Declined' || res.status === 'Denied') {{
          closeAuthModal();
          toast(isZh ? '主机已拒绝此次连接请求。' : 'Host denied the connection request.', true);
        }} else {{
          closeAuthModal();
          toast('Authorization status: ' + (res.status || 'declined'), true);
        }}
        return res;
      }}

      // Unified waiting + password flow: immediately show modal & wait for owner approval with no short timeout
      closeAuthModal();
      const gen = AUTH_FLOW_GEN;
      PENDING_AUTH_UUID = uuid;
      AUTH_WRONG_PW_ATTEMPTS = 0;
      const waitingBanner = document.getElementById('auth-waiting-banner');
      if (waitingBanner) waitingBanner.style.display = 'flex';
      document.getElementById('auth-waiting-title').textContent = isZh
        ? '正在等待主机确认…'
        : 'Waiting for host approval…';
      document.getElementById('auth-modal-hint').textContent = isZh
        ? '正在等待主机确认，也可以直接输入连接密码完成授权（连续错误 3 次将中止连接）。'
        : 'Waiting for host approval. You can also enter the host access password (3 wrong attempts abort).';
      document.getElementById('auth-password-input').value = '';
      document.getElementById('modal-authorize').style.display = 'flex';

      const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
      AUTH_WAIT_ABORT = controller;
      try {{
        const res = await api(
          'hosts/authorize',
          {{ uuid, requestApproval: true }},
          controller ? controller.signal : undefined
        );
        if (gen !== AUTH_FLOW_GEN) return res;
        if (res.readyForAppList) {{
          closeAuthModal();
          toast((isZh ? '已授权 ' : 'Authorized ') + res.name);
          await refreshHosts();
        }} else if (res.status === 'Declined' || res.status === 'Denied') {{
          closeAuthModal();
          toast(isZh ? '主机已拒绝此次连接请求。' : 'Host denied the connection request.', true);
        }} else if (res.status === 'PasswordRequired') {{
          if (waitingBanner) waitingBanner.style.display = 'none';
          document.getElementById('auth-modal-hint').textContent = isZh
            ? '请输入对方主机的连接密码以完成授权（连续错误 3 次将中止连接）。'
            : 'Enter the host access password to authorize (3 wrong attempts abort).';
        }} else if (res.status !== 'Cancelled') {{
          closeAuthModal();
          toast('Authorization status: ' + (res.status || 'declined'), true);
        }}
        return res;
      }} catch (err) {{
        if (gen !== AUTH_FLOW_GEN) return null;
        if (err && err.name === 'AbortError') return null;
        closeAuthModal();
        throw err;
      }}
    }}

    // First-time Authorize & Connect button contract
    const authBtn = document.querySelector('[data-act="authorize-and-connect"]');
    if (authBtn) {{
      authBtn.addEventListener('click', async () => {{
        const payload = {{ type: 'authorize-and-connect' }};
        window.dispatchEvent(new CustomEvent('piulink:authorize-and-connect', {{ detail: payload }}));
        if (window.ipc && typeof window.ipc.postMessage === 'function') {{
          window.ipc.postMessage(JSON.stringify(payload));
        }}
        const status = document.getElementById('piulink-auth-status');
        if (status) {{
          status.textContent = CURRENT_LANG.startsWith('zh')
            ? '正在请求设备授权并连接…'
            : 'Requesting device authorization and connection…';
        }}
        const unpaired = HOSTS.find(h => h.pairState !== 'paired');
        if (unpaired && TOKEN) {{
          try {{
            await runAuthorizeHost(unpaired.uuid);
          }} catch (e) {{
            toast(e.message, true);
          }}
        }}
      }});
    }}

    async function refreshHosts() {{
      if (!TOKEN) return;
      HOSTS = await api('hosts');
      const grid = document.getElementById('hosts-grid');
      const fileSel = document.getElementById('file-target-host');
      grid.innerHTML = '';
      if (fileSel) fileSel.innerHTML = '';
      if (!HOSTS.length) {{
        grid.innerHTML = '<div class="pl-card pl-muted">No saved hosts yet. Click "+ Add Host" or "Paste Invite".</div>';
      }}
      HOSTS.forEach(h => {{
        if (fileSel) {{
          const opt = document.createElement('option');
          opt.value = h.uuid;
          opt.textContent = h.name + ' (' + (h.manualAddress || h.localAddress || '-') + ')';
          fileSel.appendChild(opt);
        }}
        const addr = h.manualAddress || h.localAddress || h.remoteAddress || '-';
        const paired = h.pairState === 'paired';
        const card = document.createElement('div');
        card.className = 'pl-card pl-host-card';
        card.innerHTML = `
          <div class="pl-row-between">
            <strong>${{escapeHtml(h.name)}}</strong>
            <span class="pl-badge ${{paired ? 'ok' : 'warn'}}">${{paired ? 'Paired' : 'Unpaired'}}</span>
          </div>
          <div class="pl-muted" style="margin:6px 0 12px;">${{escapeHtml(addr)}}:${{h.httpPort || 48989}}</div>
          <div class="pl-actions">
            ${{paired
              ? `<button class="p-btn p-primary pl-mini-btn" data-open-host="${{h.uuid}}">Apps &amp; Stream</button>`
              : `<button class="p-btn p-primary pl-mini-btn" data-auth-host="${{h.uuid}}">Authorize &amp; Connect</button>`}}
            <button class="p-btn pl-mini-btn" data-wake-host="${{h.uuid}}">WoL</button>
            <button class="p-btn pl-mini-btn" data-del-host="${{h.uuid}}">Remove</button>
          </div>
        `;
        grid.appendChild(card);
      }});

      grid.querySelectorAll('[data-auth-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await runAuthorizeHost(b.getAttribute('data-auth-host'));
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      grid.querySelectorAll('[data-open-host]').forEach(b => b.addEventListener('click', () => openHostDetail(b.getAttribute('data-open-host'))));
      grid.querySelectorAll('[data-wake-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await api('hosts/wake', {{ uuid: b.getAttribute('data-wake-host') }});
          toast('Wake-on-LAN packet sent');
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      grid.querySelectorAll('[data-del-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await api('hosts/remove', {{ uuid: b.getAttribute('data-del-host') }});
          await refreshHosts();
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      await refreshSessions();
    }}

    async function openHostDetail(uuid) {{
      SELECTED_HOST = HOSTS.find(h => h.uuid === uuid);
      if (!SELECTED_HOST) return;
      const panel = document.getElementById('host-detail-panel');
      panel.style.display = 'block';
      document.getElementById('detail-host-title').textContent = SELECTED_HOST.name;
      const appsEl = document.getElementById('detail-apps-list');
      const dispEl = document.getElementById('detail-displays-list');
      appsEl.textContent = 'Loading apps...';
      dispEl.textContent = 'Loading displays...';
      try {{
        const apps = await api('hosts/apps', {{ uuid }});
        appsEl.innerHTML = '';
        (apps.apps || []).forEach(a => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          row.innerHTML = `<span>${{escapeHtml(a.title)}}</span><button class="p-btn p-primary pl-mini-btn">Stream</button>`;
          row.querySelector('button').addEventListener('click', async () => {{
            try {{
              const s = await api('stream/launch', {{ uuid, appId: a.id, appTitle: a.title }});
              toast('Launched stream PID ' + s.pid);
              await refreshSessions();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          appsEl.appendChild(row);
        }});
      }} catch (e) {{ appsEl.textContent = e.message; }}
      try {{
        const inv = await api('hosts/displays', {{ uuid }});
        dispEl.innerHTML = '';
        (inv.displays || []).forEach(d => {{
          const row = document.createElement('div');
          row.className = 'pl-list-row';
          row.textContent = `[${{d.captureIndex}}] ${{d.name}} ${{d.width || 0}}x${{d.height || 0}}@${{d.refreshRate || 0}}Hz${{d.isPrimary ? ' (Primary)' : ''}}`;
          dispEl.appendChild(row);
        }});
      }} catch (e) {{ dispEl.textContent = e.message; }}
    }}

    async function refreshSessions() {{
      if (!TOKEN) return;
      const list = await api('stream/sessions').catch(() => []);
      const bar = document.getElementById('active-sessions-bar');
      const wrap = document.getElementById('active-sessions-list');
      if (!list.length) {{ bar.style.display = 'none'; return; }}
      bar.style.display = 'block';
      wrap.innerHTML = '';
      list.forEach(s => {{
        const chip = document.createElement('span');
        chip.className = 'pl-badge ' + (s.running ? 'ok' : '');
        chip.innerHTML = `${{escapeHtml(s.title)}} (PID ${{s.pid}}) <button class="pl-x" data-stop="${{s.sessionId}}">×</button>`;
        chip.querySelector('button').addEventListener('click', async () => {{
          await api('stream/stop', {{ sessionId: s.sessionId }}).catch(() => {{}});
          await refreshSessions();
        }});
        wrap.appendChild(chip);
      }});
    }}

    async function refreshLocalHost() {{
      if (!TOKEN) return;
      const st = await api('local-host/status').catch(e => ({{ error: e.message }}));
      const badges = document.getElementById('lh-status-badges');
      const mode = (st.rawStatus && st.rawStatus.sessionMode) || 'unknown';
      badges.innerHTML = `
        <span class="pl-badge ${{st.hostBinaryFound ? 'ok' : 'warn'}}">Host Binary: ${{st.hostBinaryFound ? 'Ready' : 'Missing'}}</span>
        <span class="pl-badge ${{st.serviceActive ? 'ok' : ''}}">systemd: ${{st.serviceActive ? 'Active' : 'Stopped'}}</span>
        <span class="pl-badge ${{st.companionReachable ? 'ok' : ''}}">Companion 48011: ${{st.companionReachable ? 'Online' : 'Offline'}}</span>
        <span class="pl-badge ok">Mode: ${{escapeHtml(mode)}}</span>
        <span class="pl-badge ${{st.accessPasswordConfigured ? 'ok' : ''}}">Password: ${{st.accessPasswordConfigured ? 'Set' : 'Open'}}</span>
      `;
      document.querySelectorAll('[data-lh-mode]').forEach(b => {{
        b.classList.toggle('p-primary', b.getAttribute('data-lh-mode') === mode);
      }});
      const invInput = document.getElementById('lh-invite-url');
      if (st.inviteStatus && st.inviteStatus.link) {{
        invInput.value = st.inviteStatus.link;
      }} else if (st.inviteStatus && st.inviteStatus.inviteUrl) {{
        invInput.value = st.inviteStatus.inviteUrl;
      }} else if (st.inviteStatus && st.inviteStatus.url) {{
        invInput.value = st.inviteStatus.url;
      }} else {{
        invInput.value = '';
      }}
      const appList = document.getElementById('lh-approvals-pending');
      if (appList) {{
        appList.innerHTML = '';
        (st.pendingApprovals || []).forEach(req => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          row.innerHTML = `<span>${{escapeHtml(req.deviceName || 'Client')}} · ${{escapeHtml(req.peerIp || '')}}</span><span class="pl-actions"><button class="p-btn p-primary pl-mini-btn" data-ap-allow="${{escapeHtml(req.id)}}">仅允许本次</button><button class="p-btn pl-mini-btn" data-ap-deny="${{escapeHtml(req.id)}}">拒绝</button></span>`;
          row.querySelector('[data-ap-allow]').addEventListener('click', async () => {{
            try {{
              await api('local-host/approval-decide', {{ id: req.id, decision: 'allowOnce' }});
              toast('Allowed once');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          row.querySelector('[data-ap-deny]').addEventListener('click', async () => {{
            try {{
              await api('local-host/approval-decide', {{ id: req.id, decision: 'deny' }});
              toast('Denied');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          appList.appendChild(row);
        }});
      }}
      const peersList = document.getElementById('lh-peers-list');
      if (peersList) {{
        peersList.innerHTML = '';
        (st.peers || []).forEach(dev => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          const canTrust = !!st.accessPasswordConfigured;
          const label = dev.trusted ? '取消信任' : '设为信任';
          row.innerHTML = `<span>${{escapeHtml(dev.name || 'Device')}} <span class="pl-badge ${{dev.trusted ? 'ok' : ''}}">${{dev.trusted ? 'Trusted' : 'Once'}}</span></span><button class="p-btn pl-mini-btn" ${{!dev.trusted && !canTrust ? 'disabled' : ''}}>${{label}}</button>`;
          row.querySelector('button').addEventListener('click', async () => {{
            try {{
              await api('local-host/peer-trust', {{ fingerprint: dev.fingerprint, trusted: !dev.trusted }});
              toast(dev.trusted ? 'Trust revoked' : 'Device trusted');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          peersList.appendChild(row);
        }});
      }}
      const sshList = document.getElementById('lh-ssh-pending');
      sshList.innerHTML = '';
      (st.sshPending || []).forEach(req => {{
        const row = document.createElement('div');
        row.className = 'pl-row-between pl-list-row';
        row.innerHTML = `<span>${{escapeHtml(req.id || '')}} · ${{escapeHtml(req.fingerprint || '')}}</span><button class="p-btn p-primary pl-mini-btn">Approve</button>`;
        row.querySelector('button').addEventListener('click', async () => {{
          try {{
            await api('local-host/ssh-approve', {{ id: req.id, fingerprint: req.fingerprint }});
            toast('SSH request approved');
            await refreshLocalHost();
          }} catch (e) {{ toast(e.message, true); }}
        }});
        sshList.appendChild(row);
      }});
    }}

    async function refreshSsh() {{
      if (!TOKEN) return;
      const store = await api('ssh/list');
      const list = document.getElementById('ssh-profiles-list');
      const sel = document.getElementById('ssh-active-profile');
      list.innerHTML = '';
      sel.innerHTML = '';
      (store.profiles || []).forEach(p => {{
        const opt = document.createElement('option');
        opt.value = p.id;
        opt.textContent = `${{p.name}} (${{p.username}}@${{p.host}}:${{p.port}})`;
        sel.appendChild(opt);
        const card = document.createElement('div');
        card.className = 'pl-card';
        card.innerHTML = `<div class="pl-row-between"><strong>${{escapeHtml(p.name)}}</strong><button class="p-btn pl-mini-btn" data-del="${{p.id}}">Remove</button></div><div class="pl-muted">${{escapeHtml(p.username)}}@${{escapeHtml(p.host)}}:${{p.port}}</div>`;
        card.querySelector('button').addEventListener('click', async () => {{
          await api('ssh/remove', {{ id: p.id }});
          await refreshSsh();
        }});
        list.appendChild(card);
      }});
    }}

    async function refreshFiles() {{
      if (!TOKEN) return;
      const store = await api('files/list');
      const list = document.getElementById('files-queue-list');
      list.innerHTML = '';
      (store.items || []).forEach(it => {{
        const row = document.createElement('div');
        row.className = 'pl-row-between pl-card';
        row.innerHTML = `<div><strong>${{escapeHtml(it.remoteName)}}</strong> <span class="pl-badge">${{it.state}}</span><div class="pl-muted">${{it.sizeBytes}} bytes · SHA256: ${{(it.sha256 || '').slice(0,12)}}…</div></div><button class="p-btn pl-mini-btn">Cancel</button>`;
        row.querySelector('button').addEventListener('click', async () => {{
          await api('files/cancel', {{ id: it.id }});
          await refreshFiles();
        }});
        list.appendChild(row);
      }});
    }}

    async function refreshRendezvousServers() {{
      if (!TOKEN) return;
      const res = await api('rendezvous-servers');
      const box = document.getElementById('rendezvous-servers-input');
      if (box && Array.isArray(res.servers)) {{
        box.value = res.servers.join('\n');
      }}
    }}

    async function refreshPrefs() {{
      if (!TOKEN) return;
      await refreshRendezvousServers().catch(() => {{}});
      const p = await api('prefs');
      document.getElementById('pref-width').value = p.width;
      document.getElementById('pref-height').value = p.height;
      document.getElementById('pref-fps').value = p.fps;
      document.getElementById('pref-bitrate').value = p.bitrateKbps;
      document.getElementById('pref-codec').value = p.codec;
      document.getElementById('pref-audio').value = p.audioConfig;
      document.getElementById('pref-pacing').value = p.framePacing;
      document.getElementById('pref-hdr').checked = !!p.hdrEnabled;
    }}

    async function refreshDiagnostics() {{
      if (!TOKEN) return;
      const d = await api('diagnose');
      document.getElementById('diag-json').textContent = JSON.stringify(d, null, 2);
    }}

    // Modals & buttons wiring
    document.getElementById('btn-open-add-host').addEventListener('click', () => {{
      document.getElementById('modal-add-host').style.display = 'flex';
    }});
    document.getElementById('btn-cancel-add-host').addEventListener('click', () => {{
      document.getElementById('modal-add-host').style.display = 'none';
    }});
    document.getElementById('btn-submit-add-host').addEventListener('click', async () => {{
      const btn = document.getElementById('btn-submit-add-host');
      const statusEl = document.getElementById('add-host-status');
      const statusText = document.getElementById('add-host-status-text');
      const isZh = CURRENT_LANG.startsWith('zh');
      if (btn.disabled) return;
      btn.disabled = true;
      if (statusText) statusText.textContent = isZh ? '正在保存并连接主机…' : 'Saving host…';
      if (statusEl) statusEl.style.display = 'flex';
      try {{
        await api('hosts/save', {{
          name: document.getElementById('host-name').value.trim(),
          address: document.getElementById('host-address').value.trim(),
          port: Number(document.getElementById('host-port').value) || 48989,
          mac: document.getElementById('host-mac').value.trim() || null
        }});
        document.getElementById('modal-add-host').style.display = 'none';
        toast('Host saved');
        await refreshHosts();
      }} catch (e) {{ toast(e.message, true); }}
      finally {{
        btn.disabled = false;
        if (statusEl) statusEl.style.display = 'none';
      }}
    }});

    document.getElementById('btn-open-invite').addEventListener('click', () => {{
      document.getElementById('modal-invite').style.display = 'flex';
    }});
    document.getElementById('btn-cancel-invite').addEventListener('click', () => {{
      document.getElementById('modal-invite').style.display = 'none';
    }});
    document.getElementById('btn-submit-invite').addEventListener('click', async () => {{
      const btn = document.getElementById('btn-submit-invite');
      const statusEl = document.getElementById('invite-status');
      const statusText = document.getElementById('invite-status-text');
      const isZh = CURRENT_LANG.startsWith('zh');
      if (btn.disabled) return;
      btn.disabled = true;
      if (statusText) statusText.textContent = isZh ? '正在解析邀请链接并添加主机…' : 'Resolving invite link…';
      if (statusEl) statusEl.style.display = 'flex';
      try {{
        await api('hosts/import-invite', {{
          name: document.getElementById('invite-name').value.trim(),
          url: document.getElementById('invite-url').value.trim()
        }});
        document.getElementById('modal-invite').style.display = 'none';
        toast('Invite imported');
        await refreshHosts();
      }} catch (e) {{ toast(e.message, true); }}
      finally {{
        btn.disabled = false;
        if (statusEl) statusEl.style.display = 'none';
      }}
    }});

    document.getElementById('btn-close-detail').addEventListener('click', () => {{
      document.getElementById('host-detail-panel').style.display = 'none';
    }});
    document.getElementById('btn-refresh-sessions').addEventListener('click', refreshSessions);
    document.getElementById('btn-lh-refresh').addEventListener('click', refreshLocalHost);
    document.getElementById('btn-lh-start').addEventListener('click', async () => {{
      try {{ await api('local-host/start', {{}}); toast('Local host started'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-stop').addEventListener('click', async () => {{
      try {{ await api('local-host/stop', {{}}); toast('Local host stopped'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.querySelectorAll('[data-lh-mode]').forEach(b => b.addEventListener('click', async () => {{
      try {{ await api('local-host/mode', {{ mode: b.getAttribute('data-lh-mode') }}); toast('Mode updated'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }}));
    document.getElementById('btn-lh-invite-enable').addEventListener('click', async () => {{
      try {{ await api('local-host/invite', {{ action: 'enable' }}); toast('Invite enabled'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-invite-rotate').addEventListener('click', async () => {{
      try {{ await api('local-host/invite', {{ action: 'rotate' }}); toast('Invite rotated'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-invite-disable').addEventListener('click', async () => {{
      try {{ await api('local-host/invite', {{ action: 'disable' }}); toast('Invite disabled'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-invite-copy').addEventListener('click', async () => {{
      const inp = document.getElementById('lh-invite-url');
      const v = inp.value;
      if (!v) {{ toast('No invite link to copy', true); return; }}
      try {{
        await api('clipboard/write', {{ text: v }});
        toast('Copied to clipboard');
      }} catch (_e) {{
        try {{
          if (navigator.clipboard && navigator.clipboard.writeText) {{
            await navigator.clipboard.writeText(v);
            toast('Copied to clipboard (WebKit)');
            return;
          }}
        }} catch (_e2) {{}}
        inp.focus();
        inp.select();
        const ok = document.execCommand && document.execCommand('copy');
        toast(ok ? 'Copied to clipboard (DOM)' : 'Clipboard copy unavailable', !ok);
      }}
    }});
    document.getElementById('btn-cancel-auth').addEventListener('click', () => {{
      closeAuthModal();
    }});
    document.getElementById('btn-submit-auth-password').addEventListener('click', async () => {{
      if (!PENDING_AUTH_UUID) return;
      try {{
        await runAuthorizeHost(PENDING_AUTH_UUID, document.getElementById('auth-password-input').value);
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-pw-set').addEventListener('click', async () => {{
      const pw = document.getElementById('lh-access-pw-input').value || '';
      const chars = Array.from(pw);
      const hasControl = chars.some(c => {{ const code = c.codePointAt(0); return code < 0x20 || code === 0x7f; }});
      if (chars.length < 8 || chars.length > 128 || !pw.trim() || hasControl) {{
        toast('访问密码长度须为 8 到 128 个字符，不能全为空白或包含控制字符', true);
        return;
      }}
      const alreadySet = document.getElementById('lh-status-badges').textContent.includes('Password: Set');
      if (alreadySet && !window.__PIULINK_AUTOMATION__ && !window.confirm('修改本机访问密码将会断开当前远端连接，确定继续修改吗？')) {{
        return;
      }}
      try {{
        await api('local-host/access-password', {{ action: 'set', password: pw }});
        document.getElementById('lh-access-pw-input').value = '';
        toast(alreadySet ? '本机访问密码已更新，已断开当前远端连接' : '本机访问密码已设置');
        await refreshLocalHost();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-pw-clear').addEventListener('click', async () => {{
      try {{
        await api('local-host/access-password', {{ action: 'clear' }});
        toast('Access password cleared');
        await refreshLocalHost();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-ssh-save').addEventListener('click', async () => {{
      try {{
        await api('ssh/save', {{
          name: document.getElementById('ssh-name').value.trim(),
          host: document.getElementById('ssh-host').value.trim(),
          username: document.getElementById('ssh-user').value.trim(),
          port: Number(document.getElementById('ssh-port').value) || 22
        }});
        toast('SSH profile saved');
        await refreshSsh();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-ssh-run').addEventListener('click', async () => {{
      try {{
        const res = await api('ssh/exec', {{
          id: document.getElementById('ssh-active-profile').value,
          command: document.getElementById('ssh-cmd-input').value
        }});
        document.getElementById('ssh-output').textContent = (res.stdout || '') + (res.stderr ? '\n[stderr]\n' + res.stderr : '');
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-file-enqueue').addEventListener('click', async () => {{
      try {{
        await api('files/enqueue', {{
          hostUuid: document.getElementById('file-target-host').value,
          localPath: document.getElementById('file-local-path').value.trim()
        }});
        toast('File queued');
        await refreshFiles();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-files-clear').addEventListener('click', async () => {{
      await api('files/clear', {{}});
      await refreshFiles();
    }});
    document.getElementById('btn-rendezvous-save').addEventListener('click', async () => {{
      const isZh = CURRENT_LANG.startsWith('zh');
      try {{
        const raw = document.getElementById('rendezvous-servers-input').value;
        const res = await api('rendezvous-servers', {{ raw }});
        if (Array.isArray(res.servers)) {{
          document.getElementById('rendezvous-servers-input').value = res.servers.join('\n');
        }}
        toast(isZh ? '打洞服务器配置已保存' : 'Rendezvous servers saved');
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-rendezvous-reset').addEventListener('click', async () => {{
      const isZh = CURRENT_LANG.startsWith('zh');
      try {{
        const res = await api('rendezvous-servers', {{ reset: true }});
        if (Array.isArray(res.servers)) {{
          document.getElementById('rendezvous-servers-input').value = res.servers.join('\n');
        }}
        toast(isZh ? '已恢复默认打洞服务器' : 'Default rendezvous servers restored');
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-prefs-save').addEventListener('click', async () => {{
      try {{
        await api('prefs/save', {{
          width: Number(document.getElementById('pref-width').value),
          height: Number(document.getElementById('pref-height').value),
          fps: Number(document.getElementById('pref-fps').value),
          bitrateKbps: Number(document.getElementById('pref-bitrate').value),
          codec: document.getElementById('pref-codec').value,
          audioConfig: document.getElementById('pref-audio').value,
          framePacing: document.getElementById('pref-pacing').value,
          hdrEnabled: document.getElementById('pref-hdr').checked
        }});
        toast('Stream preferences saved');
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-diag-refresh').addEventListener('click', refreshDiagnostics);

    function escapeHtml(s) {{
      return String(s || '').replace(/[&<>"']/g, c => ({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]));
    }}

    applyTheme(CURRENT_THEME);
    applyI18n();
    if (TOKEN) {{
      refreshHosts().catch(() => {{}});
      if (VERIFY_ALL_BUTTONS) {{
        const sleep = ms => new Promise(r => setTimeout(r, ms));
        const waitFor = async (pred, timeoutMs = 4000) => {{
          const start = Date.now();
          while (Date.now() - start < timeoutMs) {{
            const v = pred();
            if (v) return v;
            await sleep(50);
          }}
          return null;
        }};
        setTimeout(async () => {{
          const results = [];
          const rec = (button, ok, detail) => results.push({{ button, ok: !!ok, detail: String(detail || '') }});
          const clickEl = el => {{ if (!el) return false; el.click(); return true; }};
          try {{
            // 1. Sidebar theme & language toggle
            const t0 = CURRENT_THEME;
            clickEl(document.getElementById('btn-toggle-theme'));
            await sleep(100);
            rec('btn-toggle-theme', CURRENT_THEME !== t0, `${{t0}} -> ${{CURRENT_THEME}}`);
            const l0 = CURRENT_LANG;
            clickEl(document.getElementById('btn-toggle-lang'));
            await sleep(100);
            rec('btn-toggle-lang', CURRENT_LANG !== l0, `${{l0}} -> ${{CURRENT_LANG}}`);
            // Restore light + zh-CN
            clickEl(document.getElementById('btn-toggle-theme'));
            clickEl(document.getElementById('btn-toggle-lang'));
            await sleep(100);

            // 2. All 6 nav tabs
            for (const tab of ['local-host', 'ssh', 'files', 'settings', 'diagnostics', 'devices']) {{
              const btn = document.querySelector(`.pl-nav-btn[data-tab="${{tab}}"]`);
              clickEl(btn);
              await sleep(120);
              const active = document.getElementById('tab-' + tab)?.classList.contains('active');
              rec(`nav-tab:${{tab}}`, active, active ? 'activated' : 'not active');
            }}

            // 3. Local Host access-password setup (Windows/Android aligned, NO PIN)
            clickEl(document.querySelector('.pl-nav-btn[data-tab="local-host"]'));
            await waitFor(() => document.getElementById('lh-status-badges').textContent.includes('Host Binary'));
            document.getElementById('lh-access-pw-input').value = 'PiuLink2026!';
            clickEl(document.getElementById('btn-lh-pw-set'));
            const pwSetOk = await waitFor(() => document.getElementById('lh-status-badges').textContent.includes('Password: Set'), 4000);
            rec('btn-lh-pw-set', !!pwSetOk, pwSetOk ? 'access password configured' : 'not set');

            clickEl(document.querySelector('.pl-nav-btn[data-tab="devices"]'));
            await sleep(100);

            // 4. Devices modals: open/cancel add-host & invite
            clickEl(document.getElementById('btn-open-add-host'));
            rec('btn-open-add-host', document.getElementById('modal-add-host').style.display === 'flex', 'modal opened');
            clickEl(document.getElementById('btn-cancel-add-host'));
            rec('btn-cancel-add-host', document.getElementById('modal-add-host').style.display === 'none', 'modal closed');

            clickEl(document.getElementById('btn-open-invite'));
            rec('btn-open-invite', document.getElementById('modal-invite').style.display === 'flex', 'modal opened');
            clickEl(document.getElementById('btn-cancel-invite'));
            rec('btn-cancel-invite', document.getElementById('modal-invite').style.display === 'none', 'modal closed');

            // 5. Add real loopback host via Add Host modal
            clickEl(document.getElementById('btn-open-add-host'));
            document.getElementById('host-name').value = 'Live-Loopback-Host';
            document.getElementById('host-address').value = '127.0.0.1';
            document.getElementById('host-port').value = '48989';
            document.getElementById('host-mac').value = 'AA:BB:CC:DD:EE:FF';
            clickEl(document.getElementById('btn-submit-add-host'));
            const addedCard = await waitFor(() => document.querySelector('#hosts-grid .pl-host-card'));
            rec('btn-submit-add-host', !!addedCard, addedCard ? 'card rendered' : 'no card');

            // 6. Import invite link via Invite modal
            clickEl(document.getElementById('btn-open-invite'));
            document.getElementById('invite-name').value = 'Invite-Test-Host';
            document.getElementById('invite-url').value = 'https://atipiu.org:8443/piulink/join#' + 'a'.repeat(64) + '.11111111-2222-3333-4444-555555555555.' + 'B'.repeat(64) + '.' + 'C'.repeat(64) + '.127.0.0.1:48989';
            clickEl(document.getElementById('btn-submit-invite'));
            const twoCards = await waitFor(() => document.querySelectorAll('#hosts-grid .pl-host-card').length >= 2);
            rec('btn-submit-invite', !!twoCards, `cards=${{document.querySelectorAll('#hosts-grid .pl-host-card').length}}`);

            // 7. Top banner Authorize & Connect -> Marker 0x01 returns PasswordRequired -> opens auth modal -> enter password -> real ECDSA-P256 authorization!
            clickEl(document.querySelector('[data-act="authorize-and-connect"]'));
            const authModalOpen = await waitFor(() => document.getElementById('modal-authorize').style.display === 'flex', 4000);
            rec('banner:authorize-and-connect', !!authModalOpen, authModalOpen ? 'PasswordRequired modal opened' : document.getElementById('pl-toast').textContent);

            document.getElementById('auth-password-input').value = 'PiuLink2026!';
            clickEl(document.getElementById('btn-submit-auth-password'));
            const firstPaired = await waitFor(() => document.querySelector('#hosts-grid [data-open-host]'), 5000);
            rec('modal:btn-submit-auth-password', !!firstPaired, firstPaired ? 'Authorized via Marker 0x01 ECDSA-P256' : document.getElementById('pl-toast').textContent);

            // 8. Card Authorize & Connect button (already enrolled client cert -> auto-Authorized on 2nd card via Marker 0x01!)
            const secondAuthBtn = document.querySelector('#hosts-grid [data-auth-host]');
            clickEl(secondAuthBtn);
            const allPaired = await waitFor(() => document.querySelectorAll('#hosts-grid [data-open-host]').length >= 2, 5000);
            rec('card:data-auth-host', !!allPaired, allPaired ? '2nd host auto-authorized via cert' : document.getElementById('pl-toast').textContent);

            // 8. Card WoL button
            const wolBtn = document.querySelector('#hosts-grid [data-wake-host]');
            clickEl(wolBtn);
            await sleep(200);
            rec('card:data-wake-host', document.getElementById('pl-toast').textContent.includes('Wake-on-LAN'), document.getElementById('pl-toast').textContent);

            // 9. Card Apps & Stream -> opens host detail, fetches real apps & displays
            const openBtn = document.querySelector('#hosts-grid [data-open-host]');
            clickEl(openBtn);
            const appStreamBtn = await waitFor(() => document.querySelector('#detail-apps-list button'), 5000);
            const dispRow = await waitFor(() => document.querySelector('#detail-displays-list .pl-list-row'), 5000);
            rec('card:data-open-host', !!appStreamBtn && !!dispRow, `apps=${{!!appStreamBtn}} displays=${{!!dispRow}}`);

            // 10. Detail Stream button -> launches real piulink-linux-player
            clickEl(appStreamBtn);
            const stopChipBtn = await waitFor(() => document.querySelector('#active-sessions-list [data-stop]'), 6000);
            rec('detail:stream-launch', !!stopChipBtn, stopChipBtn ? document.getElementById('pl-toast').textContent : document.getElementById('pl-toast').textContent);

            // 11. Refresh sessions button
            clickEl(document.getElementById('btn-refresh-sessions'));
            await sleep(200);
            rec('btn-refresh-sessions', document.getElementById('active-sessions-bar').style.display === 'block', 'sessions refreshed');

            // 12. Stop session button
            clickEl(document.querySelector('#active-sessions-list [data-stop]'));
            const barHidden = await waitFor(() => document.getElementById('active-sessions-bar').style.display === 'none', 4000);
            rec('session:data-stop', !!barHidden, barHidden ? 'session stopped' : 'still visible');

            // 13. Close host detail button
            clickEl(document.getElementById('btn-close-detail'));
            rec('btn-close-detail', document.getElementById('host-detail-panel').style.display === 'none', 'detail closed');

            // 14. Remove host button (remove Invite-Test-Host, keep 1 host for file enqueue)
            const delBtns = document.querySelectorAll('#hosts-grid [data-del-host]');
            const beforeDel = delBtns.length;
            clickEl(delBtns[delBtns.length - 1]);
            const afterDel = await waitFor(() => document.querySelectorAll('#hosts-grid .pl-host-card').length === beforeDel - 1);
            rec('card:data-del-host', !!afterDel, `${{beforeDel}} -> ${{document.querySelectorAll('#hosts-grid .pl-host-card').length}}`);

            // 15. Local Host tab buttons
            clickEl(document.querySelector('.pl-nav-btn[data-tab="local-host"]'));
            await waitFor(() => document.getElementById('lh-status-badges').textContent.includes('Host Binary'));
            clickEl(document.getElementById('btn-lh-refresh'));
            await sleep(300);
            rec('btn-lh-refresh', document.getElementById('lh-status-badges').textContent.includes('Companion 48011: Online'), document.getElementById('lh-status-badges').textContent.trim());

            for (const m of ['headless', 'niri', 'desktop']) {{
              clickEl(document.querySelector(`[data-lh-mode="${{m}}"]`));
              const modeOk = await waitFor(() => document.getElementById('lh-status-badges').textContent.includes(`Mode: ${{m}}`), 4000);
              rec(`btn-lh-mode:${{m}}`, !!modeOk, `mode=${{m}}`);
            }}

            clickEl(document.getElementById('btn-lh-invite-enable'));
            const inv1 = await waitFor(() => document.getElementById('lh-invite-url').value.includes('/piulink/join#'), 4000);
            const url1 = document.getElementById('lh-invite-url').value;
            rec('btn-lh-invite-enable', !!inv1, url1.slice(0, 60));

            clickEl(document.getElementById('btn-lh-invite-rotate'));
            const inv2 = await waitFor(() => {{
              const v = document.getElementById('lh-invite-url').value;
              return v.includes('/piulink/join#') && v !== url1;
            }}, 4000);
            rec('btn-lh-invite-rotate', !!inv2, inv2 ? 'rotated new link' : 'unchanged');

            clickEl(document.getElementById('btn-lh-invite-copy'));
            await sleep(250);
            rec('btn-lh-invite-copy', document.getElementById('pl-toast').textContent.includes('Copied'), document.getElementById('pl-toast').textContent);

            clickEl(document.getElementById('btn-lh-invite-disable'));
            const invOff = await waitFor(() => document.getElementById('lh-invite-url').value === '', 4000);
            rec('btn-lh-invite-disable', !!invOff, invOff ? 'disabled' : 'still populated');

            clickEl(document.getElementById('btn-lh-pw-clear'));
            const pwCleared = await waitFor(() => document.getElementById('lh-status-badges').textContent.includes('Password: Open'), 4000);
            rec('btn-lh-pw-clear', !!pwCleared, pwCleared ? 'access password cleared' : 'still set');

            // 16. SSH tab buttons
            clickEl(document.querySelector('.pl-nav-btn[data-tab="ssh"]'));
            await sleep(150);
            document.getElementById('ssh-name').value = 'Local-SSH';
            document.getElementById('ssh-host').value = '127.0.0.1';
            document.getElementById('ssh-user').value = 'atipiu-home';
            document.getElementById('ssh-port').value = '22';
            clickEl(document.getElementById('btn-ssh-save'));
            const sshSaved = await waitFor(() => document.querySelector('#ssh-profiles-list .pl-card'));
            rec('btn-ssh-save', !!sshSaved, sshSaved ? 'profile saved' : 'not saved');

            document.getElementById('ssh-cmd-input').value = 'hostname';
            clickEl(document.getElementById('btn-ssh-run'));
            const sshRan = await waitFor(() => document.getElementById('ssh-output').textContent.trim().length > 0, 5000);
            rec('btn-ssh-run', !!sshRan, document.getElementById('ssh-output').textContent.trim().slice(0, 80));

            clickEl(document.querySelector('#ssh-profiles-list button'));
            const sshRemoved = await waitFor(() => !document.querySelector('#ssh-profiles-list .pl-card'));
            rec('ssh-card:remove', !!sshRemoved, sshRemoved ? 'profile removed' : 'still present');

            // 17. Files tab buttons
            clickEl(document.querySelector('.pl-nav-btn[data-tab="files"]'));
            await sleep(150);
            document.getElementById('file-local-path').value = '/etc/hostname';
            clickEl(document.getElementById('btn-file-enqueue'));
            const fileQueued = await waitFor(() => document.querySelector('#files-queue-list .pl-card'));
            rec('btn-file-enqueue', !!fileQueued, fileQueued ? 'queued with sha256' : document.getElementById('pl-toast').textContent);

            clickEl(document.querySelector('#files-queue-list button'));
            const fileCancelled = await waitFor(() => document.getElementById('files-queue-list').textContent.includes('cancelled'));
            rec('file-item:cancel', !!fileCancelled, fileCancelled ? 'cancelled' : 'not cancelled');

            clickEl(document.getElementById('btn-files-clear'));
            const fileCleared = await waitFor(() => !document.querySelector('#files-queue-list .pl-card'));
            rec('btn-files-clear', !!fileCleared, fileCleared ? 'cleared' : 'still present');

            // 18. Settings tab button
            clickEl(document.querySelector('.pl-nav-btn[data-tab="settings"]'));
            await sleep(150);
            document.getElementById('pref-width').value = '2560';
            document.getElementById('pref-height').value = '1440';
            document.getElementById('pref-fps').value = '120';
            document.getElementById('pref-bitrate').value = '35000';
            document.getElementById('pref-codec').value = 'hevc';
            document.getElementById('pref-audio').value = 'surround51';
            document.getElementById('pref-pacing').value = 'lowest_latency';
            document.getElementById('pref-hdr').checked = true;
            clickEl(document.getElementById('btn-prefs-save'));
            const prefsOk = await waitFor(() => document.getElementById('pl-toast').textContent.includes('Stream preferences saved'));
            await refreshPrefs();
            const persisted = document.getElementById('pref-width').value === '2560' && document.getElementById('pref-codec').value === 'hevc' && document.getElementById('pref-hdr').checked;
            rec('btn-prefs-save', !!prefsOk && persisted, `2560x1440@120 hevc hdr=${{document.getElementById('pref-hdr').checked}}`);

            // 19. Diagnostics tab button
            clickEl(document.querySelector('.pl-nav-btn[data-tab="diagnostics"]'));
            await sleep(150);
            clickEl(document.getElementById('btn-diag-refresh'));
            const diagOk = await waitFor(() => document.getElementById('diag-json').textContent.includes('"platform": "linux"'));
            rec('btn-diag-refresh', !!diagOk, diagOk ? 'diagnostics JSON rendered' : 'missing');

            // 20. Local host stop + start buttons (tested last to verify live start/stop lifecycle)
            clickEl(document.querySelector('.pl-nav-btn[data-tab="local-host"]'));
            await sleep(150);
            clickEl(document.getElementById('btn-lh-stop'));
            const stopToast = await waitFor(() => document.getElementById('pl-toast').textContent.includes('stopped'), 4000);
            rec('btn-lh-stop', !!stopToast, document.getElementById('pl-toast').textContent);

            await sleep(500);
            clickEl(document.getElementById('btn-lh-start'));
            const startToast = await waitFor(() => document.getElementById('pl-toast').textContent.includes('started'), 4000);
            rec('btn-lh-start', !!startToast, document.getElementById('pl-toast').textContent);
          }} catch (err) {{
            rec('harness-exception', false, err && err.message ? err.message : String(err));
          }}
          const tabs = document.querySelectorAll('.pl-nav-btn').length;
          await api('smoke-ack', {{
            ready: true,
            title: document.title,
            theme: CURRENT_THEME,
            language: CURRENT_LANG,
            tabs,
            hasAuthButton: !!document.querySelector('[data-act="authorize-and-connect"]'),
            hasLocalHostPanel: !!document.getElementById('tab-local-host'),
            buttonResults: results
          }}).catch(() => {{}});
        }}, 250);
      }} else if (SMOKE) {{
        setTimeout(() => {{
          const tabs = document.querySelectorAll('.pl-nav-btn').length;
          const hasAuth = !!document.querySelector('[data-act="authorize-and-connect"]');
          const hasLocalHost = !!document.getElementById('tab-local-host');
          api('smoke-ack', {{
            ready: true,
            title: document.title,
            theme: CURRENT_THEME,
            language: CURRENT_LANG,
            tabs,
            hasAuthButton: hasAuth,
            hasLocalHostPanel: hasLocalHost
          }}).catch(() => {{}});
        }}, 120);
      }}
    }}
  }})();
  </script>
</body>
</html>
"#,
        lang = resolved_lang.code,
        theme_mode = theme_mode,
        css_link = css_link,
        mark_svg = mark_svg,
        icon_devices = icon_devices,
        icon_host = icon_host,
        icon_ssh = icon_ssh,
        icon_files = icon_files,
        icon_settings = icon_settings,
        icon_diag = icon_diag,
        auth_connect_label = auth_connect_label,
        token_js = token_js,
        lang_js = lang_js,
        theme_js = theme_js,
        smoke_js = if smoke_mode { "true" } else { "false" },
        verify_buttons_js = if verify_all_buttons { "true" } else { "false" },
    )
}

/// Writes the shared Matte Glass HTML/CSS/i18n/SVG UI bundle into `output_dir`.
pub fn export_ui_bundle(
    output_dir: &Path,
    language_tag: &str,
    theme: &str,
) -> Result<UiBundleManifest> {
    let resolved_lang = resolve_language(language_tag);
    let theme_mode = if theme.eq_ignore_ascii_case("dark") {
        "dark"
    } else {
        "light"
    };

    fs::create_dir_all(output_dir.join("icons"))
        .with_context(|| format!("create UI bundle dir {}", output_dir.display()))?;

    // 1. theme.css (full shared Matte Glass tokens + motion + shell layout)
    fs::write(output_dir.join("theme.css"), app_stylesheet())?;

    // 2. i18n.json
    let i18n_json = serde_json::to_string_pretty(&serde_json::json!({
        "selected": resolved_lang,
        "catalog": catalog(),
    }))?;
    fs::write(output_dir.join("i18n.json"), i18n_json)?;

    // 3. SVG mark & key icons
    let mark_svg = piulink_mark_svg(32, "piulink-mark");
    fs::write(output_dir.join("icons").join("piulink-mark.svg"), &mark_svg)?;
    fs::write(
        output_dir.join("icons").join("monitor.svg"),
        icon_svg(IconKind::Monitor, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("settings.svg"),
        icon_svg(IconKind::Settings2, 20, "p-icon", false),
    )?;
    fs::write(
        output_dir.join("icons").join("power.svg"),
        icon_svg(IconKind::Power, 20, "p-icon", false),
    )?;

    // 4. index.html
    let html = render_app_html(language_tag, theme_mode, None, false, false);
    fs::write(output_dir.join("index.html"), html)?;

    Ok(UiBundleManifest {
        output_dir: output_dir.to_path_buf(),
        language: resolved_lang.code.clone(),
        theme: theme_mode.to_string(),
        files: vec![
            "index.html".to_string(),
            "theme.css".to_string(),
            "i18n.json".to_string(),
            "icons/piulink-mark.svg".to_string(),
            "icons/monitor.svg".to_string(),
            "icons/settings.svg".to_string(),
            "icons/power.svg".to_string(),
        ],
        css_token_count: REQUIRED_CSS_TOKENS.len(),
        language_count: supported_languages().len(),
    })
}

pub fn base_theme_css_bytes() -> usize {
    PIULINK_THEME_CSS.len()
}

const LINUX_SHELL_CSS: &str = r#"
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
