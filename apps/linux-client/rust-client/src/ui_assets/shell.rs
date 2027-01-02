pub(super) struct ShellIcons<'a> {
    pub mark_svg: &'a str,
    pub devices: &'a str,
    pub host: &'a str,
    pub ssh: &'a str,
    pub files: &'a str,
    pub settings: &'a str,
    pub diag: &'a str,
    pub eye: &'a str,
    pub copy: &'a str,
    pub refresh: &'a str,
    pub sparkles: &'a str,
    pub chevron_down: &'a str,
    pub chevron_right: &'a str,
    pub check: &'a str,
    pub power: &'a str,
    pub qr: &'a str,
}

pub(super) fn render_shell_html(
    lang: &str,
    theme_mode: &str,
    css_link: &str,
    icons: &ShellIcons<'_>,
    auth_connect_label: &str,
) -> String {
    let mark_svg = icons.mark_svg;
    let icon_devices = icons.devices;
    let icon_host = icons.host;
    let icon_ssh = icons.ssh;
    let icon_files = icons.files;
    let icon_settings = icons.settings;
    let icon_diag = icons.diag;
    let icon_eye = icons.eye;
    let icon_copy = icons.copy;
    let icon_refresh = icons.refresh;
    let icon_sparkles = icons.sparkles;
    let icon_chevron_down = icons.chevron_down;
    let icon_chevron_right = icons.chevron_right;
    let icon_check = icons.check;
    let icon_power = icons.power;
    let icon_qr = icons.qr;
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
    <!-- V6.6 Unified Top Bar -->
    <header class="pl-top">
      <div class="pl-topinner">
        <div class="pl-brand">
          {mark_svg}
          <span class="pl-brand-title">PiuLink</span>
          <span class="pl-brand-sub" data-i18n="suiteSubtitle">Linux 整合端</span>
        </div>

        <nav class="pl-mainnav" role="tablist" aria-label="主导航">
          <button class="pl-nav-btn active" data-tab="devices" type="button">{icon_devices}<span data-i18n="navDevices">我的设备</span></button>
          <button class="pl-nav-btn" data-tab="files" type="button">{icon_files}<span data-i18n="navFiles">文件传输</span></button>
          <button class="pl-nav-btn" data-tab="settings" data-top-settings="1" type="button">{icon_settings}<span data-i18n="navSettings">设置</span></button>
        </nav>

        <div class="pl-topacts">
          <button class="pl-nav-btn pl-top-diag" data-tab="diagnostics" type="button">{icon_diag}<span data-i18n="navDiagShort">设备自查</span></button>
          <button id="btn-toggle-theme" class="pl-top-util" type="button" data-i18n="toggleTheme">切换主题</button>
          <button id="btn-toggle-lang" class="pl-top-util" type="button">中 / EN</button>
        </div>
      </div>
    </header>

    <main class="pl-main">
      <div id="pl-toast" class="pl-toast" role="status" aria-live="polite"></div>

      <!-- TAB: DEVICES -->
      <section id="tab-devices" class="pl-tab active">
        <div class="pl-container">
          <header class="pl-header">
            <div>
              <h1 data-i18n="remoteControlTitle">远程控制</h1>
              <p class="pl-muted" data-i18n="devicesSub">管理远程 PiuLink 主机、邀请链接 P2P 直连、屏幕与多窗口串流</p>
            </div>
            <div class="pl-actions">
              <button id="btn-discover-lan" class="p-btn" type="button" data-i18n="scanLanBtn">扫描局域网</button>
              <button id="btn-open-history" class="p-btn" type="button" data-i18n="connHistoryBtn">连接历史</button>
              <button id="btn-open-invite" class="p-btn" type="button" data-i18n="pasteInvite">粘贴邀请链接</button>
              <button id="btn-open-add-host" class="p-btn p-primary" type="button" data-i18n="addHost">+ 添加主机</button>
            </div>
          </header>

          <div id="pl-notices-stack" class="p-notice-stack" style="display:none;"></div>

          <div class="pl-home-top">
            <!-- LEFT COLUMN: Role ① Control another computer + My Devices -->
            <div class="pl-home-left">
              <section id="hero-remote-control" class="pl-card v6-hero-card">
                <div class="v6-hero-head">
                  <span class="v6-hero-eyebrow">
                    <span class="v6-step-badge">1</span>
                    <span data-i18n="roleStepControl">控制别人的电脑</span>
                  </span>
                  <span class="v6-hero-pill" data-i18n="heroCodePill">九位远控码 · 临时/固定密码</span>
                </div>
                <h2 class="v6-hero-title" data-i18n="heroConnectTitle">连接到另一台电脑</h2>
                <p class="v6-hero-guide" data-i18n="heroConnectGuide">在对方电脑的 PiuLink 首页找到「本机远控码」和「临时密码」，填入下方即可连接。</p>
                <div class="v6-hero-form">
                  <div class="v6-hero-code-wrap">
                    <input id="hero-remote-code" class="pl-input v6-hero-code-input" type="text" autocomplete="off" data-i18n-placeholder="placeholder_remoteTarget" placeholder="对方的 9 位远控码，如 123 456 789（也可粘贴邀请链接 / IP）" />
                    <button id="btn-hero-history-toggle" class="v6-hero-history-btn" type="button" title="历史 9 位远控码与连接记录" aria-label="连接历史">🕒 ▾</button>
                    <div id="hero-history-dropdown" class="v6-hero-history-dropdown" style="display:none;" role="listbox" aria-label="9 位远控码连接历史"></div>
                  </div>
                  <div class="v6-hero-pwd-row">
                    <div class="v6-hero-pwd-wrap">
                      <input id="hero-remote-password" class="pl-input v6-hero-pwd-input" type="password" autocomplete="off" data-i18n-placeholder="placeholder_remotePassword" placeholder="对方的临时密码或固定密码（已信任的设备可不填）" />
                      <button id="btn-hero-pwd-eye" class="v6-hero-eye-btn" type="button" aria-label="显示或隐藏密码" title="显示或隐藏密码">{icon_eye}</button>
                    </div>
                    <button id="btn-hero-connect-code" class="p-btn p-primary v6-hero-connect-btn" type="button" data-i18n="heroConnectBtn">连接桌面 ↗</button>
                  </div>
                  <label class="v6-hero-remember">
                    <input id="hero-remember-password" type="checkbox" />
                    <span data-i18n="heroRememberPwd">记住此设备连接密码（本地保存，下次自动验证）</span>
                  </label>
                </div>
              </section>

              <section id="first-time-access" class="pl-card pl-banner" style="display:none;">
                <div>
                  <strong data-i18n="firstTimeTitle">首次连接设备</strong>
                  <div class="pl-muted" data-i18n="firstTimeHint">未授权主机需先完成设备指纹验证与授权，再拉取远程应用列表。</div>
                </div>
                <button type="button" data-act="authorize-and-connect" class="p-btn p-primary">{auth_connect_label}</button>
              </section>
              <p id="piulink-auth-status" role="status" aria-live="polite" class="pl-muted" style="margin:4px 0 10px;"></p>

              <div id="active-sessions-bar" class="pl-card pl-livebar" style="display:none;">
                <div class="pl-row-between">
                  <strong data-i18n="activeStreams">运行中的串流窗口</strong>
                  <div class="pl-actions">
                    <select id="ctrl-session-select" class="pl-input" style="max-width:220px;padding:4px 8px;font-size:12px;"></select>
                    <button id="btn-refresh-sessions" class="p-btn pl-mini-btn" type="button" data-i18n="refresh">刷新</button>
                  </div>
                </div>
                <div id="active-sessions-list" class="pl-chips" style="margin-top:8px;"></div>

                <div id="stream-control-panel" class="v6-stream-panel" style="display:none;">
                  <!-- 1. 常用 -->
                  <div class="v6-ctrl-group">
                    <div class="v6-ctrl-group-head">
                      <span class="v6-ctrl-group-title" data-i18n="ctrlGroupCommon">常用</span>
                    </div>
                    <div class="v6-ctrl-tiles">
                      <button id="btn-ctrl-fullscreen" class="v6-ctrl-tile" type="button">
                        <span class="v6-ctrl-tile-ico">⛶</span>
                        <span data-i18n="ctrlFullscreen">全屏</span>
                      </button>
                      <button id="btn-ctrl-mute" class="v6-ctrl-tile" type="button">
                        <span class="v6-ctrl-tile-ico">🔇</span>
                        <span data-i18n="ctrlMute">静音</span>
                      </button>
                      <label class="v6-ctrl-tile v6-ctrl-tile-check" for="ctrl-privacy-screen">
                        <input id="ctrl-privacy-screen" type="checkbox" class="v6-sr-check" />
                        <span class="v6-ctrl-tile-ico">🛡</span>
                        <span data-i18n="ctrlPrivacyScreenShort">隐私屏</span>
                      </label>
                      <button id="btn-ctrl-view-only" class="v6-ctrl-tile" type="button">
                        <span class="v6-ctrl-tile-ico">👁</span>
                        <span data-i18n="ctrlViewOnly">仅观看</span>
                      </button>
                    </div>
                  </div>

                  <!-- 2. 画面与画质 -->
                  <div class="v6-ctrl-group">
                    <div class="v6-ctrl-group-head">
                      <span class="v6-ctrl-group-title" data-i18n="ctrlGroupVideo">画面与画质</span>
                    </div>
                    <div class="v6-ctrl-row">
                      <span class="v6-ctrl-row-label" data-i18n="ctrlBitrateCap">码率上限</span>
                      <div class="pl-actions" style="gap:6px;">
                        <select id="ctrl-bitrate-select" class="pl-input" style="width:120px;padding:4px 8px;font-size:12px;" aria-label="Live Bitrate">
                          <option value="5000">5 Mbps</option>
                          <option value="10000">10 Mbps</option>
                          <option value="15000">15 Mbps</option>
                          <option value="20000" selected>20 Mbps</option>
                          <option value="35000">35 Mbps</option>
                          <option value="50000">50 Mbps</option>
                          <option value="80000">80 Mbps</option>
                        </select>
                        <button id="btn-ctrl-bitrate" class="p-btn pl-mini-btn" type="button" data-i18n="ctrlApplyBitrate">应用码率</button>
                      </div>
                    </div>
                  </div>

                  <!-- 3. 鼠标与键盘 -->
                  <div class="v6-ctrl-group">
                    <div class="v6-ctrl-group-head">
                      <span class="v6-ctrl-group-title" data-i18n="ctrlGroupInput">鼠标与键盘</span>
                    </div>
                    <div class="pl-muted" style="font-size:12px;margin-bottom:6px;" data-i18n="ctrlBuiltInShortcuts">快捷组合键</div>
                    <div class="pl-actions" style="flex-wrap:wrap;gap:6px;margin-bottom:10px;">
                      <button class="p-btn pl-mini-btn" type="button" data-chord-cad="1">Ctrl+Alt+Del</button>
                      <button class="p-btn pl-mini-btn" type="button" data-chord-vk="76" data-chord-mod="8">Win+L</button>
                      <button class="p-btn pl-mini-btn" type="button" data-chord-vk="9" data-chord-mod="4">Alt+Tab</button>
                      <button class="p-btn pl-mini-btn" type="button" data-chord-vk="27" data-chord-mod="3">Ctrl+Shift+Esc</button>
                      <button class="p-btn pl-mini-btn" type="button" data-chord-vk="68" data-chord-mod="8">Win+D</button>
                    </div>
                    <div class="pl-muted" style="font-size:12px;margin-bottom:6px;" data-i18n="ctrlCustomShortcuts">自定义快捷键</div>
                    <div id="custom-shortcuts-list" class="pl-chips" style="margin-bottom:8px;"></div>
                    <div class="pl-actions" style="flex-wrap:wrap;gap:6px;align-items:center;">
                      <label style="font-size:12px;"><input id="sc-mod-ctrl" type="checkbox" /> Ctrl</label>
                      <label style="font-size:12px;"><input id="sc-mod-alt" type="checkbox" /> Alt</label>
                      <label style="font-size:12px;"><input id="sc-mod-shift" type="checkbox" /> Shift</label>
                      <label style="font-size:12px;"><input id="sc-mod-win" type="checkbox" /> Win</label>
                      <select id="sc-key-vk" class="pl-input" style="width:110px;padding:4px 8px;font-size:12px;" aria-label="Shortcut Key">
                        <option value="65">A</option><option value="66">B</option><option value="67" selected>C</option><option value="68">D</option>
                        <option value="69">E</option><option value="70">F</option><option value="71">G</option><option value="72">H</option>
                        <option value="73">I</option><option value="74">J</option><option value="75">K</option><option value="76">L</option>
                        <option value="77">M</option><option value="78">N</option><option value="79">O</option><option value="80">P</option>
                        <option value="81">Q</option><option value="82">R</option><option value="83">S</option><option value="84">T</option>
                        <option value="85">U</option><option value="86">V</option><option value="87">W</option><option value="88">X</option>
                        <option value="89">Y</option><option value="90">Z</option>
                        <option value="48">0</option><option value="49">1</option><option value="50">2</option><option value="51">3</option>
                        <option value="52">4</option><option value="53">5</option><option value="54">6</option><option value="55">7</option>
                        <option value="56">8</option><option value="57">9</option>
                        <option value="112">F1</option><option value="113">F2</option><option value="114">F3</option><option value="115">F4</option>
                        <option value="116">F5</option><option value="117">F6</option><option value="118">F7</option><option value="119">F8</option>
                        <option value="120">F9</option><option value="121">F10</option><option value="122">F11</option><option value="123">F12</option>
                        <option value="9">Tab</option><option value="27">Esc</option><option value="46">Delete</option>
                        <option value="13">Enter</option><option value="32">Space</option><option value="8">Backspace</option>
                        <option value="36">Home</option><option value="35">End</option><option value="33">PgUp</option><option value="34">PgDn</option>
                        <option value="37">Left</option><option value="38">Up</option><option value="39">Right</option><option value="40">Down</option>
                      </select>
                      <input id="sc-label" class="pl-input" style="max-width:160px;padding:4px 8px;font-size:12px;" data-i18n-placeholder="placeholder_shortcutName" placeholder="自定义名称 (如 复制)" />
                      <button id="btn-sc-add" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="ctrlAddShortcut">+ 添加快捷键</button>
                    </div>
                  </div>

                  <!-- 4. 会话工具 -->
                  <div class="v6-ctrl-group">
                    <div class="v6-ctrl-group-head">
                      <span class="v6-ctrl-group-title" data-i18n="ctrlGroupTools">会话工具</span>
                    </div>
                    <div class="v6-ctrl-row">
                      <div class="pl-actions" style="flex-wrap:wrap;gap:10px;align-items:center;">
                        <button id="btn-ctrl-files" class="p-btn p-tint pl-mini-btn" type="button" data-i18n="ctrlInStreamFiles">文件传输</button>
                        <label style="display:inline-flex;align-items:center;gap:6px;font-size:12.5px;cursor:pointer;color:var(--text);">
                          <input id="ctrl-lock-disconnect" type="checkbox" />
                          <span data-i18n="ctrlLockDisconnect">断开后锁定主机</span>
                        </label>
                      </div>
                    </div>
                  </div>

                  <!-- 5. 性能浮层 -->
                  <div class="v6-ctrl-group">
                    <div class="v6-ctrl-group-head">
                      <span class="v6-ctrl-group-title" data-i18n="ctrlGroupPerf">性能浮层</span>
                      <button id="btn-ctrl-stats" class="p-btn pl-mini-btn" type="button" data-i18n="ctrlStats">切换 HUD</button>
                    </div>
                    <div class="pl-muted" style="font-size:11.5px;" data-i18n="ctrlPerfHint">关闭：远端画面零遮挡（排查卡顿时可开启 HUD 查看帧率与延迟）</div>
                  </div>

                  <!-- 6. 底部：断开串流 -->
                  <div class="v6-ctrl-foot">
                    <button id="btn-ctrl-disconnect" class="p-btn p-danger pl-mini-btn" type="button">{icon_power}<span data-i18n="ctrlDisconnect">断开串流</span></button>
                  </div>
                </div>
              </div>

              <div id="lan-discover-panel" class="pl-card" style="display:none;margin-bottom:14px;">
                <div class="pl-row-between" style="margin-bottom:8px;">
                  <strong data-i18n="lanDiscoverTitle">局域网在线设备扫描</strong>
                  <button id="btn-close-discover" class="p-btn pl-mini-btn" type="button">×</button>
                </div>
                <div id="lan-discover-list" class="pl-list"></div>
              </div>

              <div class="pl-section-head">
                <div class="pl-section-title">
                  <h3 data-i18n="devicesTitle">我的设备</h3>
                  <span id="hosts-count-pill" class="v6-count">0</span>
                </div>
                <span class="v6-section-tip" data-i18n="devicesSectionTip">点「连接」开始远控 · 可在卡片中管理应用、唤醒或移除</span>
              </div>

              <div id="hosts-grid" class="pl-grid">
                <div class="v6-dev-empty">
                  <span class="v6-dev-empty-icon">{icon_devices}</span>
                  <div class="v6-dev-empty-copy">
                    <strong data-i18n="emptyHostsTitle">还没有保存的设备</strong>
                    <small data-i18n="emptyHostsDesc">可在上方输入对方 9 位远控码直连，或点击右侧按钮手动添加局域网主机。</small>
                  </div>
                  <button id="btn-empty-add-host" class="p-btn p-tint pl-mini-btn" type="button" data-i18n="addHost">+ 添加主机</button>
                </div>
              </div>

              <div id="host-detail-panel" class="pl-card" style="display:none;margin-top:18px;">
                <div class="pl-row-between">
                  <h2 id="detail-host-title">Host</h2>
                  <button id="btn-close-detail" class="p-btn pl-mini-btn" type="button">×</button>
                </div>
                <div class="pl-detail-cols">
                  <div>
                    <h3 data-i18n="remoteApps" style="margin-bottom:10px;">远程应用</h3>
                    <div id="detail-apps-list" class="pl-list"></div>
                  </div>
                  <div>
                    <h3 data-i18n="remoteDisplays" style="margin-bottom:10px;">可用屏幕</h3>
                    <div id="detail-displays-list" class="pl-list"></div>
                  </div>
                </div>
              </div>
            </div>

            <!-- RIGHT COLUMN: Role ② Let others control this computer -->
            <aside id="home-local-host-card" class="pl-card v6-host-home-card" aria-label="让别人控制本机">
              <div class="v6-host-home-head">
                <h2>
                  <span class="v6-step-badge is-soft">2</span>
                  <span data-i18n="roleStepHost">让别人控制本机</span>
                </h2>
                <span id="home-lh-status-pill" class="pl-badge ok" data-i18n="hostStatusReady">已就绪</span>
              </div>
              <p class="v6-host-hint" data-i18n="homeHostHint">把远控码和临时密码告诉对方，即可连接本机。</p>

              <div class="v6-host-cred-stack">
                <div class="v6-cred-tile">
                  <span class="v6-cred-label" data-i18n="homeRemoteCodeLabel">本机远控码</span>
                  <div class="v6-cred-main">
                    <span id="home-lh-remote-code" class="v6-cred-val is-primary">--- --- ---</span>
                    <div class="v6-cred-acts">
                      <button id="btn-home-lh-code-copy" class="v6-icon-btn" type="button" title="复制本机远控码" aria-label="复制本机远控码">{icon_copy}</button>
                    </div>
                  </div>
                </div>

                <div class="v6-cred-tile">
                  <span class="v6-cred-label" data-i18n="tempPasswordLabel">临时密码</span>
                  <div class="v6-cred-main">
                    <span id="home-lh-temp-pw-display" class="v6-cred-val is-masked" data-raw="">••••••</span>
                    <div class="v6-cred-acts">
                      <button id="btn-home-lh-temp-pw-eye" class="v6-icon-btn" type="button" title="显示或隐藏临时密码" aria-label="显示或隐藏临时密码">{icon_eye}</button>
                      <button id="btn-home-lh-temp-pw-copy" class="v6-icon-btn" type="button" title="复制临时密码" aria-label="复制临时密码">{icon_copy}</button>
                      <button id="btn-home-lh-temp-pw-rotate" class="v6-icon-btn" type="button" title="刷新临时密码" aria-label="刷新临时密码">{icon_refresh}</button>
                    </div>
                  </div>
                </div>
              </div>

              <div class="v6-host-meta-rows">
                <div class="v6-host-meta-row">
                  <span class="pl-muted" data-i18n="rotationPolicyLabel">切换策略</span>
                  <select id="home-lh-temp-pw-rotation" class="pl-input v6-host-mini-select" aria-label="临时密码切换策略">
                    <option value="afterUse" data-i18n="rotateOnce">用一次切换</option>
                    <option value="every5Min" data-i18n="rotate5">5 分钟切换</option>
                    <option value="every10Min" data-i18n="rotate10">10 分钟切换</option>
                    <option value="customMinutes" data-i18n="rotateSpecified">指定时间切换</option>
                    <option value="never" data-i18n="rotateNever">不切换</option>
                  </select>
                </div>
                <div class="v6-host-meta-row">
                  <span class="pl-muted" data-i18n="fixedPwdLabel">固定密码</span>
                  <div class="pl-actions" style="gap:8px;">
                    <span id="home-lh-fixed-pw-state" class="pl-muted" style="font-size:12.5px;">未设置</span>
                    <button id="btn-home-lh-goto-pw" class="p-btn p-soft pl-mini-btn" type="button" style="height:26px;padding:0 10px;font-size:12px;" data-i18n="editBtn">修改</button>
                  </div>
                </div>
              </div>

              <div class="v6-host-center">
                <div class="v6-host-art-box" aria-hidden="true">
                  {icon_qr}
                </div>
                <div class="v6-host-center-copy">
                  <strong id="home-lh-hostname">本机 Linux</strong>
                  <div id="home-lh-service-line" class="v6-host-status-line">
                    <span class="v6-dot is-ok"></span>
                    <span id="home-lh-service-text">服务就绪</span>
                  </div>
                  <div class="v6-host-scan-tip" data-i18n="homeHostShareTip">手机扫码或复制邀请链接也能跨网连接</div>
                </div>
              </div>

              <div class="v6-host-actions">
                <button id="btn-home-lh-invite-copy" class="p-btn p-primary v6-host-copy-btn" type="button">{icon_copy}<span data-i18n="copyInviteLink">复制邀请链接</span></button>
              </div>

              <button id="btn-home-lh-center" class="v6-host-center-link" type="button">
                <span class="v6-host-center-link-left">{icon_host}<span data-i18n="hostCenterLink">本机被控中心</span></span>
                <span class="v6-host-center-link-right"><span id="home-lh-trusted-count">0 台已信任</span>{icon_chevron_right}</span>
              </button>
            </aside>
          </div>
        </div>
      </section>

      <!-- TAB: FILES -->
      <section id="tab-files" class="pl-tab">
        <div class="pl-container">
          <header class="pl-header">
            <div>
              <h1 data-i18n="filesTitle">文件传输</h1>
              <p class="pl-muted" data-i18n="filesSub">通过 Companion mTLS 双向传输文件：上传本地文件、浏览远端目录并下载到本机</p>
            </div>
            <div class="pl-actions">
              <button id="btn-remote-roots" class="p-btn" type="button" data-i18n="browseRemoteBtn">浏览远端目录</button>
              <button id="btn-files-clear" class="p-btn" type="button" data-i18n="clearFinished">清理已完成</button>
            </div>
          </header>

          <div class="pl-card" style="margin-bottom:16px;">
            <div class="pl-row-between" style="margin-bottom:10px;">
              <strong data-i18n="uploadCardTitle">上传本地文件到远端主机 (mTLS)</strong>
              <span id="file-transfer-status" class="pl-muted" style="font-size:12.5px;"></span>
            </div>
            <div class="pl-row-gap">
              <select id="file-target-host" class="pl-input" style="max-width:260px;"></select>
              <input id="file-local-path" class="pl-input" placeholder="/home/user/example.zip" />
              <button id="btn-file-upload" class="p-btn p-primary" type="button" data-i18n="uploadFileNow">立即上传</button>
              <button id="btn-file-enqueue" class="p-btn" type="button" title="加入后台上传队列" data-i18n="enqueueFile">加入队列</button>
            </div>
          </div>

          <div class="pl-card" style="margin-bottom:16px;">
            <div class="pl-row-between" style="margin-bottom:10px;">
              <div>
                <strong data-i18n="remoteBrowserTitle">远端电脑文件浏览（点击下载到 ~/Downloads/PiuLink/）</strong>
                <div id="remote-current-path" class="pl-muted" style="font-size:12px;margin-top:2px;">尚未加载远端目录</div>
              </div>
              <div class="pl-actions">
                <button id="btn-remote-up" class="p-btn pl-mini-btn" type="button" disabled data-i18n="remoteParentDir">返回上级</button>
                <button id="btn-remote-refresh" class="p-btn pl-mini-btn" type="button" data-i18n="refresh">刷新</button>
              </div>
            </div>
            <div id="remote-roots-bar" class="pl-chips" style="margin-bottom:10px;"></div>
            <div id="remote-files-list" class="pl-list"></div>
          </div>

          <div class="pl-muted" style="font-size:12.5px;margin-bottom:8px;" data-i18n="transferHistoryTitle">传输记录与队列</div>
          <div id="files-queue-list" class="pl-list"></div>
        </div>
      </section>

      <!-- V6.6 SETTINGS 3-SCOPE ROLE SWITCHER & SUB-TABS (Shared across settings / local-host / ssh / diagnostics) -->
      <div id="pl-settings-chrome" class="pl-settings-chrome">
        <div class="pl-container">
          <div class="set-top">
            <div class="set-nav">
              <nav class="roleseg" aria-label="设置角色">
                <button type="button" data-role-switch="settings" data-i18n="roleRemote">控制远端</button>
                <button type="button" class="pl-nav-btn" data-tab="local-host" data-role-switch="local-host">{icon_host}<span data-i18n="roleHost">本机被控</span></button>
                <button type="button" data-role-switch="diagnostics" data-i18n="roleGeneral">通用与诊断</button>
              </nav>
              <span class="pl-rule" aria-hidden="true"></span>
              <nav id="pl-subtabs-remote" class="subtabs" aria-label="控制远端设置">
                <button type="button" class="on" data-role-switch="settings" data-i18n="subStreamNet">画面与网络</button>
              </nav>
              <nav id="pl-subtabs-host" class="subtabs" aria-label="本机被控设置" hidden>
                <button type="button" data-role-switch="local-host" data-i18n="subHostService">被控服务与授权</button>
                <button type="button" class="pl-nav-btn" data-tab="ssh" data-role-switch="ssh">{icon_ssh}<span data-i18n="navSsh">SSH 终端</span></button>
              </nav>
              <nav id="pl-subtabs-general" class="subtabs" aria-label="通用与诊断设置" hidden>
                <button type="button" class="on" data-role-switch="diagnostics" data-i18n="navDiag">诊断与更新</button>
              </nav>
            </div>
          </div>
          <div id="pl-settings-scope-hint" class="v6-scope-hint" role="note">
            {icon_sparkles}
            <span id="pl-settings-scope-hint-text">「控制远端」决定你用本机连接其他电脑时的画面、声音与键鼠体验；修改后点底部保存即可生效。</span>
          </div>
        </div>
      </div>

      <!-- TAB: SETTINGS (Role: 控制远端) -->
      <section id="tab-settings" class="pl-tab">
        <div class="pl-container">
          <div class="sec-list">
            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="settingsStreamMetaTitle">画面、帧率与音频</h2>
                <p data-i18n="settingsSub">配置默认分辨率、帧率、码率、编码格式、帧同步与 HDR 偏好。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefResolution">分辨率 (宽 × 高)</span>
                      <small data-i18n="prefResolutionHint">连接远端主机时的默认视频流分辨率</small>
                    </div>
                    <div class="pl-srow-widget">
                      <select id="pref-res-preset" class="pl-select" aria-label="Resolution preset">
                        <option value="match_client" data-i18n="resMatch">跟随主控端（填满屏幕）</option>
                        <option value="custom" data-i18n="customOption">自定义</option>
                        <option value="1280x720">1280×720</option>
                        <option value="1920x1080">1920×1080</option>
                        <option value="1920x1200">1920×1200</option>
                        <option value="2560x1440">2560×1440</option>
                        <option value="2560x1600">2560×1600</option>
                        <option value="2880x1800">2880×1800</option>
                        <option value="3440x1440">3440×1440</option>
                        <option value="3840x2160">3840×2160</option>
                      </select>
                      <input id="pref-width" class="pl-input" type="number" min="320" max="7680" step="2" value="1920" aria-label="Width" />
                      <span class="pl-muted">×</span>
                      <input id="pref-height" class="pl-input" type="number" min="320" max="7680" step="2" value="1080" aria-label="Height" />
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefFps">帧率上限 (FPS)</span>
                      <small data-i18n="prefFpsHint">目标串流刷新率</small>
                    </div>
                    <div class="pl-srow-widget">
                      <input id="pref-fps" class="pl-input" type="number" min="15" max="240" value="60" aria-label="FPS" />
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefBitrate">目标码率 (kbps)</span>
                      <small data-i18n="prefBitrateHint">更高码率提供更清晰画面，建议局域网 20000+ kbps</small>
                    </div>
                    <div class="pl-srow-widget">
                      <input id="pref-bitrate" class="pl-input" type="number" value="20000" aria-label="Bitrate (kbps)" />
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefCodec">视频编码格式</span>
                      <small data-i18n="prefCodecHint">优先使用硬件编解码支持的格式</small>
                    </div>
                    <div class="pl-srow-widget">
                      <select id="pref-codec" class="pl-input" aria-label="Codec">
                        <option value="auto">Auto</option>
                        <option value="h264">H.264</option>
                        <option value="hevc">HEVC (H.265)</option>
                        <option value="av1">AV1</option>
                      </select>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefAudio">音频声道</span>
                      <small data-i18n="prefAudioHint">远端声音回传声道布局</small>
                    </div>
                    <div class="pl-srow-widget">
                      <select id="pref-audio" class="pl-input" aria-label="Audio">
                        <option value="stereo">Stereo</option>
                        <option value="surround51">5.1 Surround</option>
                        <option value="surround71">7.1 Surround</option>
                      </select>
                    </div>
                  </div>
                  <div class="pl-srow v6-collapse-wrap">
                    <button id="btn-pref-advanced-toggle" class="v6-collapse-row" type="button" aria-expanded="false" aria-controls="pref-advanced-body">
                      <div class="pl-srow-label">
                        <span data-i18n="prefAdvancedTitle">进阶画质选项（帧同步 / HDR / 鼠标指针）</span>
                        <small data-i18n="prefAdvancedHint">默认已按最佳兼容性配置 · 仅在有特殊需求时展开调整</small>
                      </div>
                      <span class="v6-collapse-chev">{icon_chevron_down}</span>
                    </button>
                  </div>
                  <div id="pref-advanced-body" class="v6-collapse-body" hidden>
                    <div class="pl-srow">
                      <div class="pl-srow-label">
                        <span data-i18n="prefPacing">帧同步策略 (Pacing)</span>
                        <small data-i18n="prefPacingHint">在最低延迟与画面平滑度之间平衡</small>
                      </div>
                      <div class="pl-srow-widget">
                        <select id="pref-pacing" class="pl-input" aria-label="Pacing">
                          <option value="balanced">Balanced</option>
                          <option value="lowest_latency">Lowest Latency</option>
                          <option value="smoothest_video">Smoothest Video</option>
                        </select>
                      </div>
                    </div>
                    <div class="pl-srow">
                      <div class="pl-srow-label">
                        <span>HDR</span>
                        <small data-i18n="prefHdrHint">在支持的显示器与编码器上启用 HDR 10-bit 串流</small>
                      </div>
                      <div class="pl-srow-widget">
                        <label class="pl-switch" aria-label="HDR">
                          <input id="pref-hdr" type="checkbox" />
                        </label>
                      </div>
                    </div>
                    <div class="pl-srow">
                      <div class="pl-srow-label">
                        <span data-i18n="prefCursorScale">鼠标指针大小</span>
                        <small data-i18n="prefCursorScaleHint">调整串流窗口内本地鼠标指针缩放比例（1%–200%，默认 100%）</small>
                      </div>
                      <div class="pl-srow-widget" style="display:flex;align-items:center;gap:10px;">
                        <input id="pref-cursor-scale" type="range" min="1" max="200" step="1" value="100" aria-label="鼠标指针大小" style="width:150px;" />
                        <span id="pref-cursor-scale-val" style="min-width:44px;text-align:right;font-variant-numeric:tabular-nums;">100%</span>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section id="super-screen-prefs-card" class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="superScreenMetaTitle">超级屏与会话操控</h2>
                <p data-i18n="superScreenMetaHint">对齐 V6.6 桌面端策略：自动匹配远端虚拟屏、隐私防窥屏、断开锁屏与系统快捷键接管。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefSmartSuperScreen">自动匹配超级屏（虚拟显示器）</span>
                      <small data-i18n="prefSmartSuperScreenHint">连接支持虚拟屏的主机时，自动切至超级屏匹配本机分辨率与比例</small>
                    </div>
                    <div class="pl-srow-widget">
                      <label class="pl-switch" aria-label="自动匹配超级屏">
                        <input id="pref-smart-super-screen" type="checkbox" checked />
                      </label>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefPrivacyScreen">隐私屏（熄灭远端实体显示器）</span>
                      <small data-i18n="prefPrivacyScreenHint">串流期间要求远端主机仅保留虚拟屏并熄灭实体屏幕防窥</small>
                    </div>
                    <div class="pl-srow-widget">
                      <label class="pl-switch" aria-label="隐私屏">
                        <input id="pref-privacy-screen" type="checkbox" />
                      </label>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefLockOnDisconnect">断开串流后自动锁定远端主机</span>
                      <small data-i18n="prefLockOnDisconnectHint">结束远程桌面会话时自动触发主机锁屏</small>
                    </div>
                    <div class="pl-srow-widget">
                      <label class="pl-switch" aria-label="断开后锁屏">
                        <input id="pref-lock-on-disconnect" type="checkbox" />
                      </label>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="prefCaptureSystemKeys">全屏串流时接管系统快捷键</span>
                      <small data-i18n="prefCaptureSystemKeysHint">将 Alt+Tab、Super 等系统组合键直接发送给远端主机</small>
                    </div>
                    <div class="pl-srow-widget">
                      <label class="pl-switch" aria-label="接管系统快捷键">
                        <input id="pref-capture-system-keys" type="checkbox" checked />
                      </label>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="syncClipboard">串流时同步文本剪贴板</span>
                      <small data-i18n="syncClipboardHint">从下次连接起，仅在单个活动会话中双向同步新复制的文字，可能包含敏感信息。</small>
                    </div>
                    <div class="pl-srow-widget">
                      <label class="pl-switch" aria-label="同步文本剪贴板">
                        <input id="pref-sync-clipboard" type="checkbox" />
                      </label>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section id="rendezvous-servers-card" class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="rendezvousTitle">打洞服务器（支持多个，每行一个，并发优先取最快）</h2>
                <p data-i18n="rendezvousHint">客户端解析/打洞与本机被控端发布将同时并发连接以下服务器，谁先通就用谁。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <textarea id="rendezvous-servers-input" class="pl-input" rows="4" style="width:100%;font-family:Consolas,monospace;resize:vertical;" placeholder="https://47.93.41.226:8443/piulink/&#10;https://atipiu.org:8443/piulink/"></textarea>
                  <div class="pl-actions" style="margin-top:12px;justify-content:flex-end;">
                    <button id="btn-rendezvous-reset" class="p-btn" type="button" data-i18n="rendezvousReset">恢复默认</button>
                    <button id="btn-rendezvous-save" class="p-btn p-primary" type="button" data-i18n="rendezvousSave">保存</button>
                  </div>
                </div>
              </div>
            </section>
          </div>
          <div class="v6-sticky-foot">
            <span class="v6-foot-note">{icon_check}<span id="prefs-sticky-note" data-i18n="prefsStickyNote">修改后点击保存，下次连接时生效（运行中会话的码率会实时同步）</span></span>
            <button id="btn-prefs-save" class="p-btn p-primary" type="button" data-i18n="saveSettings">保存串流设置</button>
          </div>
        </div>
      </section>

      <!-- TAB: LOCAL HOST (Role: 本机被控 -> 被控服务与授权) -->
      <section id="tab-local-host" class="pl-tab">
        <div class="pl-container">
          <div id="lh-env-strip" class="pl-env-strip" aria-label="Linux 环境就绪状态"></div>
          <div class="sec-list">
            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="hostServiceStatus">服务与会话模式</h2>
                <p data-i18n="localHostSub">Linux 单一整合端内置被控服务：启停、模式切换、远程邀请与设备授权。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="localHostTitle">本机被控端</span>
                      <div id="lh-status-badges" class="pl-chips" style="margin-top:8px;"></div>
                    </div>
                    <div class="pl-srow-widget">
                      <button id="btn-lh-onboarding" class="p-btn pl-mini-btn" type="button" data-i18n="onboardButton">新手引导</button>
                      <button id="btn-lh-refresh" class="p-btn pl-mini-btn" type="button" data-i18n="refresh">刷新状态</button>
                      <button id="btn-lh-start" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="startHost">启动/恢复被控端</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="hostSessionMode">采集会话模式</span>
                      <small data-i18n="hostSessionModeHint">按当前桌面环境切换 Desktop / Niri / Headless 模式</small>
                    </div>
                    <div class="pl-srow-widget">
                      <div class="pl-seg">
                        <button class="p-btn pl-mini-btn" data-lh-mode="desktop" type="button">Desktop</button>
                        <button class="p-btn pl-mini-btn" data-lh-mode="niri" type="button">Niri</button>
                        <button class="p-btn pl-mini-btn" data-lh-mode="headless" type="button">Headless</button>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section id="lh-virtual-display-card" class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="hostVddTitle">显示与虚拟屏幕（超级屏）</h2>
                <p data-i18n="hostVddHint">基于 Linux 内核 DRM VKMS 挂载真实虚拟显示器，无物理屏或需要独立超级屏时一键启用。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="vddDriver">Linux 虚拟屏驱动 (VKMS)</span>
                      <small id="lh-vdd-status">正在检测本机显示器与 VKMS 虚拟屏模块…</small>
                    </div>
                    <div class="pl-srow-widget">
                      <select id="lh-vdd-res" class="pl-select" aria-label="虚拟屏分辨率">
                        <option value="1920x1080@60">1920×1080 @ 60Hz</option>
                        <option value="2560x1440@60">2560×1440 @ 60Hz</option>
                        <option value="2560x1600@60">2560×1600 @ 60Hz</option>
                        <option value="3840x2160@60">3840×2160 @ 60Hz</option>
                        <option value="1920x1080@120">1920×1080 @ 120Hz</option>
                      </select>
                      <button id="btn-lh-vdd-create" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="vddCreate">创建虚拟屏</button>
                      <button id="btn-lh-vdd-remove" class="p-btn pl-mini-btn" type="button" data-i18n="vddRemove">移除虚拟屏</button>
                      <button id="btn-lh-vdd-install-guide" class="p-btn pl-mini-btn" type="button" style="display:none;" data-i18n="vddInstall">复制 VKMS 安装命令</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label" style="width:100%;">
                      <span data-i18n="vddInventory">当前可用显示器</span>
                      <div id="lh-displays-list" class="pl-vdd-list" style="margin-top:8px;"></div>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section id="lh-virtual-audio-card" class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="audioSetup">虚拟音频与外设驱动引导</h2>
                <p>检测并引导安装 Linux 虚拟麦克风、虚拟扬声器（PipeWire / PulseAudio）及虚拟输入（/dev/uinput）所需依赖。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span>虚拟麦克风驱动 (PipeWire / PulseAudio · pactl + pacat)</span>
                      <small id="lh-vmic-status">正在检测虚拟麦克风音频依赖…</small>
                    </div>
                    <div class="pl-srow-widget">
                      <span id="lh-vmic-badge" class="pl-badge">检测中</span>
                      <button id="btn-lh-vmic-guide" class="p-btn pl-mini-btn" type="button" data-i18n="audioInstall">复制安装命令</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span>虚拟扬声器驱动 (PipeWire / PulseAudio · module-null-sink)</span>
                      <small id="lh-vspeaker-status">正在检测虚拟扬声器输出依赖…</small>
                    </div>
                    <div class="pl-srow-widget">
                      <span id="lh-vspeaker-badge" class="pl-badge">检测中</span>
                      <button id="btn-lh-vspeaker-guide" class="p-btn pl-mini-btn" type="button" data-i18n="audioSpeakerInstall">复制虚拟扬声器命令</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span>虚拟键鼠 / 手柄输入驱动 (/dev/uinput)</span>
                      <small id="lh-uinput-status">正在检测 /dev/uinput 写权限…</small>
                    </div>
                    <div class="pl-srow-widget">
                      <span id="lh-uinput-badge" class="pl-badge">检测中</span>
                      <button id="btn-lh-uinput-guide" class="p-btn pl-mini-btn" type="button" style="display:none;" data-i18n="inputPermission">复制授权命令</button>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="hostRemoteCodeCard">本机远控码与临时密码</h2>
                <p data-i18n="hostRemoteCodeHint">将 9 位本机远控码与临时密码（或永久访问密码）提供给控制端即可快速直连。</p>
              </div>
              <div class="sec-card">
                <div class="surface">
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="remoteCodeLabel">本机远控码（9 位）</span>
                      <small data-i18n="remoteCodeSubHint">与本机身份绑定的 9 位数字远控码</small>
                    </div>
                    <div class="pl-srow-widget">
                      <input id="lh-remote-code" class="pl-input" type="text" readonly placeholder="--- --- ---" style="max-width:170px;font-family:Consolas,monospace;font-weight:600;letter-spacing:1px;text-align:center;" />
                      <button id="btn-lh-remote-code-copy" class="p-btn p-tint pl-mini-btn" type="button" data-i18n="copy">复制</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="tempPasswordLabel">临时密码</span>
                      <small data-i18n="tempPasswordSubHint">6 位随机临时密码，可随时刷新；也可在下方设置永久访问密码</small>
                    </div>
                    <div class="pl-srow-widget">
                      <div class="v6-inline-pwd-wrap">
                        <input id="lh-temp-password" class="pl-input" type="password" data-i18n-placeholder="placeholder_temporaryPassword" placeholder="4-32 位临时密码" maxlength="32" style="max-width:150px;font-family:Consolas,monospace;font-weight:600;letter-spacing:1px;text-align:center;padding-right:34px;" />
                        <button id="btn-lh-temp-pw-eye" class="v6-inline-eye-btn" type="button" title="显示或隐藏临时密码" aria-label="显示或隐藏临时密码">{icon_eye}</button>
                      </div>
                      <button id="btn-lh-temp-pw-save" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="saveSimple">保存</button>
                      <button id="btn-lh-temp-pw-copy" class="p-btn p-tint pl-mini-btn" type="button" data-i18n="copy">复制</button>
                      <button id="btn-lh-temp-pw-rotate" class="p-btn pl-mini-btn" type="button" data-i18n="rotateTempPassword">刷新</button>
                    </div>
                  </div>
                  <div class="pl-srow">
                    <div class="pl-srow-label">
                      <span data-i18n="rotationChoice">切换策略</span>
                      <small data-i18n="rotationHelp">控制临时密码自动轮换时机（默认用一次后切换）</small>
                    </div>
                    <div class="pl-srow-widget">
                      <select id="lh-temp-pw-rotation" class="pl-input" style="max-width:140px;">
                        <option value="afterUse" data-i18n="rotateOnce">用一次切换</option>
                        <option value="every5Min" data-i18n="rotate5">5 分钟切换</option>
                        <option value="every10Min" data-i18n="rotate10">10 分钟切换</option>
                        <option value="customMinutes" data-i18n="rotateSpecified">指定时间切换</option>
                        <option value="never" data-i18n="rotateNever">不切换</option>
                      </select>
                      <input id="lh-temp-pw-rotation-mins" class="pl-input" type="number" min="1" max="1440" value="30" style="max-width:74px;display:none;text-align:right;" />
                      <button id="btn-lh-temp-pw-rotation-save" class="p-btn p-primary pl-mini-btn" type="button" style="display:none;" data-i18n="saveSimple">保存</button>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="hostInviteCard">远程邀请链接 (P2P)</h2>
                <p data-i18n="hostInviteMetaHint">设置访问密码后默认自动开启跨网 P2P 直连邀请，支持随时轮换链接。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <input id="lh-invite-url" class="pl-input" type="text" readonly data-i18n-placeholder="placeholder_generatedInvitation" placeholder="设置访问密码后自动生成邀请链接" />
                  <div class="pl-actions" style="margin-top:12px;">
                    <button id="btn-lh-invite-enable" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="enableInvite">生成/刷新邀请</button>
                    <button id="btn-lh-invite-rotate" class="p-btn pl-mini-btn" type="button" data-i18n="rotateInvite">轮换</button>
                    <button id="btn-lh-invite-copy" class="p-btn p-tint pl-mini-btn" type="button" data-i18n="copy">复制</button>
                  </div>
                </div>
              </div>
            </section>

            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="accessPasswordCard">连接访问密码</h2>
                <p data-i18n="accessPasswordHint">远程设备首次连接需验证证书与连接访问密码，或在主机端弹窗确认授权。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <div class="pl-row-gap">
                    <input id="lh-access-pw-input" class="pl-input" type="password" data-i18n-placeholder="placeholder_accessPassword" placeholder="输入访问密码" />
                    <button id="btn-lh-pw-set" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="setPassword">保存密码</button>
                    <button id="btn-lh-pw-clear" class="p-btn pl-mini-btn" type="button" data-i18n="clearPassword">清除</button>
                  </div>
                  <h4 style="margin-top:18px;margin-bottom:8px;" data-i18n="pendingApprovalsTitle">待确认设备连接</h4>
                  <div id="lh-approvals-pending" class="pl-list"></div>
                  <h4 style="margin-top:16px;margin-bottom:8px;" data-i18n="pairedPeersTitle">已连接设备</h4>
                  <div id="lh-peers-list" class="pl-list"></div>
                  <h4 style="margin-top:16px;margin-bottom:8px;" data-i18n="sshPendingTitle">待批准 SSH 请求</h4>
                  <div id="lh-ssh-pending" class="pl-list"></div>
                </div>
              </div>
            </section>
          </div>
        </div>
      </section>

      <!-- TAB: SSH (Role: 本机被控 -> SSH 终端) -->
      <section id="tab-ssh" class="pl-tab">
        <div class="pl-container">
          <div class="sec-list">
            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="sshTitle">SSH 终端与文件浏览</h2>
                <p data-i18n="sshSub">管理 SSH 配置并执行远程命令或列出目录。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <div class="pl-form-grid">
                    <input id="ssh-name" class="pl-input" data-i18n-placeholder="placeholder_sshName" placeholder="名称 (如 Workstation)" />
                    <input id="ssh-host" class="pl-input" data-i18n-placeholder="placeholder_address" placeholder="主机 IP / 域名" />
                    <input id="ssh-user" class="pl-input" data-i18n-placeholder="placeholder_username" placeholder="用户名" />
                    <input id="ssh-port" class="pl-input" type="number" value="22" data-i18n-placeholder="placeholder_port" placeholder="端口" />
                  </div>
                  <div class="pl-actions" style="margin-top:12px;justify-content:flex-end;">
                    <button id="btn-ssh-save" class="p-btn p-primary" type="button" data-i18n="saveProfile">保存 SSH 配置</button>
                  </div>
                </div>
                <div id="ssh-profiles-list" class="pl-grid"></div>
              </div>
            </section>

            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="sshExecTitle">远程命令执行</h2>
                <p data-i18n="sshExecHint">选择已保存的 SSH 主机并运行命令查看实时输出。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <div class="pl-row-gap">
                    <select id="ssh-active-profile" class="pl-input" style="max-width:260px;"></select>
                    <input id="ssh-cmd-input" class="pl-input" value="uname -a" data-i18n-placeholder="placeholder_command" placeholder="输入远程命令..." />
                    <button id="btn-ssh-run" class="p-btn p-primary" type="button" data-i18n="runCmd">执行</button>
                  </div>
                  <pre id="ssh-output" class="pl-pre"></pre>
                </div>
              </div>
            </section>
          </div>
        </div>
      </section>

      <!-- TAB: DIAGNOSTICS (Role: 通用与诊断 + Top Bar 设备自查) -->
      <section id="tab-diagnostics" class="pl-tab">
        <div class="pl-container">
          <div class="sec-list">
            <section class="sec-row">
              <div class="sec-meta">
                <h2 data-i18n="diagTitle">诊断与更新</h2>
                <p data-i18n="diagSub">检查本机 Wayland/X11、播放器、被控端组件与版本信息。</p>
              </div>
              <div class="sec-card">
                <div class="surface pad">
                  <div class="pl-row-between" style="margin-bottom:10px;">
                    <strong data-i18n="diagReportLabel">本机运行环境自查结果</strong>
                    <button id="btn-diag-refresh" class="p-btn p-primary pl-mini-btn" type="button" data-i18n="refresh">刷新诊断</button>
                  </div>
                  <pre id="diag-json" class="pl-pre">Loading...</pre>
                  <p class="pl-muted" style="margin-top:12px;">
                    Official Releases: <code>https://blog.atipiu.org/piulink/</code>
                  </p>
                </div>
              </div>
            </section>
          </div>
        </div>
      </section>
    </main>
  </div>

  <!-- MODAL: ADD HOST -->
  <div id="modal-add-host" class="pl-modal" style="display:none;">
    <div class="pl-modal-card">
      <h2 data-i18n="addHostTitle">添加远程主机</h2>
      <div class="pl-form-stack">
        <input id="host-name" class="pl-input" data-i18n-placeholder="placeholder_hostName" placeholder="主机名称 (如 My-Desktop)" />
        <input id="host-address" class="pl-input" data-i18n-placeholder="placeholder_addTarget" placeholder="9 位远控码、邀请链接或局域网 IP (如 192.168.1.50)" />
        <input id="host-port" class="pl-input" type="number" value="48989" data-i18n-placeholder="placeholder_httpPort" placeholder="HTTP 端口 (默认 48989)" />
        <input id="host-mac" class="pl-input" data-i18n-placeholder="placeholder_macAddress" placeholder="MAC 地址 (可选，用于 WoL)" />
      </div>
      <div id="add-host-status" class="pl-status-pill" style="display:none;margin-top:12px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <span id="add-host-status-text" data-i18n="hostSaving">正在保存主机…</span>
      </div>
      <div class="pl-actions" style="margin-top:18px;justify-content:flex-end;">
        <button id="btn-cancel-add-host" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-add-host" class="p-btn p-primary" type="button" data-i18n="save">保存</button>
      </div>
    </div>
  </div>

  <!-- MODAL: INVITE LINK -->
  <div id="modal-invite" class="pl-modal" style="display:none;">
    <div class="pl-modal-card">
      <h2 data-i18n="pasteInviteTitle">解析并保存邀请链接 (P2P)</h2>
      <div class="pl-form-stack">
        <input id="invite-name" class="pl-input" data-i18n-placeholder="placeholder_nickname" placeholder="设备备注名 (可选)" />
        <textarea id="invite-url" class="pl-input" rows="3" data-i18n-placeholder="placeholder_inviteTarget" placeholder="9 位远控码、邀请链接或局域网 IP"></textarea>
      </div>
      <div id="invite-status" class="pl-status-pill" style="display:none;margin-top:12px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <span id="invite-status-text" data-i18n="parsingInvitation">正在解析邀请链接…</span>
      </div>
      <div class="pl-actions" style="margin-top:18px;justify-content:flex-end;">
        <button id="btn-cancel-invite" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-invite" class="p-btn p-primary" type="button" data-i18n="parseAndSave">解析并添加</button>
      </div>
    </div>
  </div>

  <!-- MODAL: UNIFIED WAITING + PASSWORD DEVICE ACCESS AUTHORIZATION (NO PIN) -->
  <div id="modal-authorize" class="pl-modal" style="display:none;">
    <div class="pl-modal-card">
      <h2 data-i18n="authModalTitle">主机连接授权</h2>
      <div id="auth-waiting-banner" class="pl-status-pill" style="margin:8px 0 12px;">
        <span class="pl-spinner" aria-hidden="true"></span>
        <strong id="auth-waiting-title" data-i18n="authWaitingTitle">正在等待主机确认…</strong>
      </div>
      <p id="auth-modal-hint" class="pl-muted" style="margin:6px 0 12px;" data-i18n="approvalWait">正在等待主机确认，也可以直接输入连接密码完成授权（连续错误 3 次将中止连接）。</p>
      <div class="pl-form-stack">
        <input id="auth-password-input" class="pl-input" type="password" data-i18n-placeholder="placeholder_connectionPassword" placeholder="输入连接密码" />
        <label style="display:inline-flex;align-items:center;gap:8px;margin-top:8px;font-size:12.5px;color:var(--muted);cursor:pointer;user-select:none;">
          <input id="auth-remember-password" type="checkbox" />
          <span data-i18n="rememberPasswordLocal">记住密码（本地保存，下次连接自动验证）</span>
        </label>
      </div>
      <div class="pl-actions" style="margin-top:18px;justify-content:flex-end;">
        <button id="btn-cancel-auth" class="p-btn" type="button" data-i18n="cancel">取消</button>
        <button id="btn-submit-auth-password" class="p-btn p-primary" type="button" data-i18n="authorizeBtn">验证并授权</button>
      </div>
    </div>
  </div>

  <!-- MODAL: CONNECTION HISTORY (9-DIGIT REMOTE CODES & RECENT TARGETS) -->
  <div id="modal-history" class="pl-modal" style="display:none;">
    <div class="pl-modal-card" style="max-width:540px;width:92vw;">
      <div class="pl-row-between" style="margin-bottom:10px;">
        <h2 style="margin:0;" data-i18n="historyTitle">连接历史 · 9 位远控码记录</h2>
        <button id="btn-clear-history-modal" class="p-btn pl-mini-btn" type="button" data-i18n="clearCodes">清空历史</button>
      </div>
      <div id="history-modal-list" style="display:flex;flex-direction:column;gap:8px;max-height:56vh;overflow-y:auto;"></div>
      <div class="pl-actions" style="margin-top:16px;justify-content:flex-end;">
        <button id="btn-close-history-modal" class="p-btn" type="button" data-i18n="closeModal">关闭</button>
      </div>
    </div>
  </div>

  <!-- MODAL: HOST FIRST-INSTALL ONBOARDING -->
  <div id="modal-host-onboarding" class="pl-modal" style="display:none;">
    <div class="pl-modal-card" style="max-width:680px;width:92vw;max-height:86vh;display:flex;flex-direction:column;">
      <div class="pl-row-between" style="margin-bottom:8px;">
        <div>
          <div id="ob-step-counter" class="pl-muted" style="font-size:12px;">第 1 步 / 共 3 步</div>
          <h2 id="ob-step-title" style="margin:2px 0 0;" data-i18n="guideHeading">PiuLink Host · 首次使用引导</h2>
        </div>
        <button id="btn-ob-close" class="p-btn pl-mini-btn" type="button" aria-label="关闭">×</button>
      </div>
      <div id="ob-badge" style="margin-bottom:10px;padding:8px 12px;border-radius:10px;font-size:12px;"></div>
      <div id="ob-pills" style="display:flex;flex-wrap:wrap;gap:6px;margin-bottom:12px;"></div>
      <div id="ob-body" style="overflow-y:auto;flex:1;padding-right:4px;"></div>
      <div class="pl-row-between" style="margin-top:14px;padding-top:12px;border-top:1px solid var(--line);">
        <div>
          <button id="btn-ob-skip" class="p-btn" type="button" data-i18n="skipGuide">跳过引导</button>
        </div>
        <div class="pl-actions">
          <button id="btn-ob-prev" class="p-btn" type="button" style="display:none;" data-i18n="guidePrevious">← 上一步</button>
          <button id="btn-ob-next" class="p-btn p-primary" type="button" data-i18n="guideNext">下一步 →</button>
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
        icon_eye = icon_eye,
        icon_copy = icon_copy,
        icon_refresh = icon_refresh,
        icon_sparkles = icon_sparkles,
        icon_chevron_down = icon_chevron_down,
        icon_chevron_right = icon_chevron_right,
        icon_check = icon_check,
        icon_power = icon_power,
        icon_qr = icon_qr,
        auth_connect_label = auth_connect_label,
    )
}
