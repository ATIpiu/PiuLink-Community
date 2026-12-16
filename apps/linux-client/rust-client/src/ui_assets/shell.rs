#[allow(clippy::too_many_arguments)]
pub(super) fn render_shell_html(
    lang: &str,
    theme_mode: &str,
    css_link: &str,
    mark_svg: &str,
    icon_devices: &str,
    icon_host: &str,
    icon_ssh: &str,
    icon_files: &str,
    icon_settings: &str,
    icon_diag: &str,
    auth_connect_label: &str,
) -> String {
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
            <button id="btn-lh-onboarding" class="p-btn" type="button">新手引导</button>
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

  <!-- MODAL: HOST FIRST-INSTALL ONBOARDING -->
  <div id="modal-host-onboarding" class="pl-modal" style="display:none;">
    <div class="pl-modal-card pl-card" style="max-width:680px;width:92vw;max-height:86vh;display:flex;flex-direction:column;">
      <div class="pl-row-between" style="margin-bottom:8px;">
        <div>
          <div id="ob-step-counter" class="pl-muted" style="font-size:12px;">第 1 步 / 共 5 步</div>
          <h2 id="ob-step-title" style="margin:2px 0 0;">PiuLink Host · 首次使用引导</h2>
        </div>
        <button id="btn-ob-close" class="p-btn pl-mini-btn" type="button" aria-label="关闭">×</button>
      </div>
      <div id="ob-badge" style="margin-bottom:10px;padding:8px 12px;border-radius:10px;font-size:12px;"></div>
      <div id="ob-pills" style="display:flex;flex-wrap:wrap;gap:6px;margin-bottom:12px;"></div>
      <div id="ob-body" style="overflow-y:auto;flex:1;padding-right:4px;"></div>
      <div class="pl-row-between" style="margin-top:14px;padding-top:12px;border-top:1px solid rgba(128,128,128,0.2);">
        <div>
          <button id="btn-ob-skip" class="p-btn" type="button">跳过引导</button>
        </div>
        <div class="pl-actions">
          <button id="btn-ob-prev" class="p-btn" type="button" style="display:none;">← 上一步</button>
          <button id="btn-ob-next" class="p-btn p-primary" type="button">下一步 →</button>
        </div>
      </div>
    </div>
  </div>

  <script>
"#,
        lang = lang,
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
    )
}