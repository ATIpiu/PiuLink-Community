pub(super) fn render_script_core(
    token_js: &str,
    smoke_js: &str,
    verify_buttons_js: &str,
    lang_js: &str,
    theme_js: &str,
) -> String {
    format!(
        r#"  (function () {{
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
        navDiagShort: '设备自查',
        roleRemote: '控制远端',
        roleHost: '本机被控',
        roleGeneral: '通用与诊断',
        subStreamNet: '画面与网络',
        subHostService: '被控服务与授权',
        settingsStreamMetaTitle: '画面、帧率与音频',
        prefResolution: '分辨率 (宽 × 高)',
        prefResolutionHint: '连接远端主机时的默认视频流分辨率',
        prefFps: '帧率上限 (FPS)',
        prefFpsHint: '目标串流刷新率',
        prefBitrate: '目标码率 (kbps)',
        prefBitrateHint: '更高码率提供更清晰画面，建议局域网 20000+ kbps',
        prefCodec: '视频编码格式',
        prefCodecHint: '优先使用硬件编解码支持的格式',
        prefAudio: '音频声道',
        prefAudioHint: '远端声音回传声道布局',
        prefPacing: '帧同步策略 (Pacing)',
        prefPacingHint: '在最低延迟与画面平滑度之间平衡',
        prefHdrHint: '在支持的显示器与编码器上启用 HDR 10-bit 串流',
        hostSessionMode: '采集会话模式',
        hostSessionModeHint: '按当前桌面环境切换 Desktop / Niri / Headless 模式',
        hostInviteMetaHint: '开启后可生成跨网直连邀请链接，随时支持轮换或关闭。',
        sshExecTitle: '远程命令执行',
        sshExecHint: '选择已保存的 SSH 主机并运行命令查看实时输出。',
        diagReportLabel: '本机运行环境自查结果',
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
        navDiagShort: 'Self-Check',
        roleRemote: 'Control Remote',
        roleHost: 'Local Host',
        roleGeneral: 'General & Diag',
        subStreamNet: 'Video & Network',
        subHostService: 'Host Service & Auth',
        settingsStreamMetaTitle: 'Video, FPS & Audio',
        prefResolution: 'Resolution (W × H)',
        prefResolutionHint: 'Default stream resolution when connecting to remote hosts',
        prefFps: 'Frame Rate Cap (FPS)',
        prefFpsHint: 'Target stream refresh rate',
        prefBitrate: 'Target Bitrate (kbps)',
        prefBitrateHint: 'Higher bitrate improves sharpness; 20000+ kbps recommended on LAN',
        prefCodec: 'Video Codec',
        prefCodecHint: 'Prefer a codec supported by hardware encode/decode',
        prefAudio: 'Audio Channels',
        prefAudioHint: 'Remote audio channel layout',
        prefPacing: 'Frame Pacing',
        prefPacingHint: 'Balance between lowest latency and smoothest video',
        prefHdrHint: 'Enable 10-bit HDR streaming on supported displays and encoders',
        hostSessionMode: 'Capture Session Mode',
        hostSessionModeHint: 'Switch between Desktop / Niri / Headless for your environment',
        hostInviteMetaHint: 'Enable P2P invite links for cross-network direct connections.',
        sshExecTitle: 'Remote Command Execution',
        sshExecHint: 'Pick a saved SSH host and run commands to view output.',
        diagReportLabel: 'Local Environment Self-Check',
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

    // Tab & V6.6 Settings 3-Scope Role switching
    function switchTab(tab) {{
      if (!tab) return;
      document.querySelectorAll('.pl-tab').forEach(s => s.classList.toggle('active', s.id === 'tab-' + tab));

      const isSettingsScope = tab === 'settings' || tab === 'local-host' || tab === 'ssh' || tab === 'diagnostics';
      const chrome = document.getElementById('pl-settings-chrome');
      if (chrome) chrome.classList.toggle('visible', isSettingsScope);

      // Highlight top bar & nav buttons
      document.querySelectorAll('.pl-nav-btn').forEach(b => {{
        const bt = b.getAttribute('data-tab');
        if (b.hasAttribute('data-top-settings')) {{
          b.classList.toggle('active', tab === 'settings' || tab === 'local-host' || tab === 'ssh');
          b.classList.toggle('on', tab === 'settings' || tab === 'local-host' || tab === 'ssh');
        }} else {{
          const isMatch = bt === tab;
          b.classList.toggle('active', isMatch);
          b.classList.toggle('on', isMatch);
        }}
      }});

      // Sync 3-scope role switcher & contextual sub-tabs
      const role = tab === 'settings' ? 'remote' : (tab === 'diagnostics' ? 'general' : 'host');
      document.querySelectorAll('.roleseg button').forEach(b => {{
        const target = b.getAttribute('data-role-switch');
        const on = (role === 'remote' && target === 'settings')
          || (role === 'host' && target === 'local-host')
          || (role === 'general' && target === 'diagnostics');
        b.classList.toggle('on', on);
      }});

      const subRemote = document.getElementById('pl-subtabs-remote');
      const subHost = document.getElementById('pl-subtabs-host');
      const subGeneral = document.getElementById('pl-subtabs-general');
      if (subRemote) subRemote.hidden = role !== 'remote';
      if (subHost) {{
        subHost.hidden = role !== 'host';
        subHost.querySelectorAll('button').forEach(b => {{
          b.classList.toggle('on', b.getAttribute('data-role-switch') === tab);
        }});
      }}
      if (subGeneral) subGeneral.hidden = role !== 'general';

      if (tab === 'local-host') refreshLocalHost();
      if (tab === 'diagnostics') refreshDiagnostics();
      if (tab === 'ssh') refreshSsh();
      if (tab === 'files') refreshFiles();
      if (tab === 'settings') refreshPrefs();
    }}

    document.querySelectorAll('.pl-nav-btn').forEach(btn => {{
      btn.addEventListener('click', () => {{
        switchTab(btn.getAttribute('data-tab'));
      }});
    }});

    document.querySelectorAll('[data-role-switch]').forEach(btn => {{
      if (btn.classList.contains('pl-nav-btn')) return;
      btn.addEventListener('click', () => {{
        switchTab(btn.getAttribute('data-role-switch'));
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
"#,
        token_js = token_js,
        smoke_js = smoke_js,
        verify_buttons_js = verify_buttons_js,
        lang_js = lang_js,
        theme_js = theme_js,
    )
}