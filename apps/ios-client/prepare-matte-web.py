"""Copy the checked-out Android Matte page into the generated iOS Xcode app."""
import re
import subprocess
import sys
from pathlib import Path

CANONICAL = Path("piulink-android/app/src/main/assets/matte_ui/index.html")
RESOURCE = "PiuLinkMatte.html"


def apply_glass_preview(html: str) -> str:
    # Keep Android's multi-device home cards, route tags, and pairing/action subtitles
    # intact; only adapt discovery, settings, input guards, and app-search focus for iOS.
    topbar = '          <div class="p-topbar-actions">\n'
    html = html.replace(topbar, topbar + '''            <button class="p-top-new p-lan-discover" type="button" aria-label="局域网发现" onclick="startIOSDiscovery()">
              局域网
            </button>
''', 1)

    new_connection_start = html.index("  if (state.modal === 'new_conn') {")
    new_connection_end = html.index("  if (state.modal === 'discovering') {", new_connection_start)
    new_connection = html[new_connection_start:new_connection_end]
    new_connection = new_connection.replace(
        "openModal('discovering'); if(native()) native().refreshDiscovery();",
        "startIOSDiscovery()"
    )
    html = html[:new_connection_start] + new_connection + html[new_connection_end:]

    discovery_end = html.index("  if (state.modal === 'pairing') {", new_connection_start)
    discovery_start = html.index("  if (state.modal === 'discovering') {", new_connection_start)
    html = html[:discovery_start] + '''  if (state.modal === 'discovering') {
    const online = state.devices.filter(device => device.online);
    const summary = iosDiscovery.scanning ? '正在查找局域网电脑…' :
      online.length ? `找到 ${online.length} 台在线电脑` : '未发现可用电脑';
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>局域网发现</h2>
        <button class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-banner" role="status" aria-live="polite">${ico(iosDiscovery.scanning ? 'loader' : online.length ? 'check' : 'alert', 17, iosDiscovery.scanning ? 'p-spinner' : '')}<span>${summary}</span></div>
        ${online.length ? `<div class="p-modal-group">${online.map(device => {
          const status = statusMeta(device);
          const route = cleanRoute(device.activeAddress);
          const sub = route ? `${status.text} · ${route}` : status.text;
          return `<button class="p-list-item" type="button" onclick="choosePreviewDevice(${iosMatteArg(device.uuid)})">
            ${ico('monitor', 19)}<span><strong>${esc(device.remark || device.name || '未命名电脑')}</strong><small>${esc(sub)}</small></span>${ico('chevronRight', 17)}
          </button>`;
        }).join('')}</div>` : iosDiscovery.scanning ? '' : '<p class="p-note">请确认已允许本地网络访问，且手机和电脑连接到同一局域网。</p>'}
      </div>
      <div class="p-modal-foot">
        ${iosDiscovery.fromNew ? `<button class="p-btn p-secondary" type="button" onclick="openModal('new_conn')">返回</button>` : ''}
        <button class="p-btn p-secondary" type="button" onclick="startIOSDiscovery()" ${iosDiscovery.scanning ? 'disabled' : ''}>重新扫描</button>
      </div>`;
    return;
  }

''' + html[discovery_end:]
    html = html.replace("function selectAndConnect(uuid) {", """function choosePreviewDevice(uuid) {
  state.selectedUuid = uuid;
  if (native()) native().selectHost(uuid);
  closeModal();
  renderHome();
}

function selectAndConnect(uuid) {""")
    html = html.replace("function openModal(kind) {", '''const iosDiscovery = {scanning: false, fromNew: false, timer: null};

function startIOSDiscovery() {
  if (state.connectingUuid || (iosDiscovery.scanning && state.modal === 'discovering')) return;
  if (state.modal !== 'discovering') iosDiscovery.fromNew = state.modal === 'new_conn';
  clearTimeout(iosDiscovery.timer);
  iosDiscovery.scanning = true;
  openModal('discovering');
  native()?.refreshDiscovery();
  // Bonjour's background browse repeats every five seconds; leave time for its responses.
  iosDiscovery.timer = setTimeout(() => {
    iosDiscovery.scanning = false;
    if (state.modal === 'discovering') renderModal();
  }, 8000);
}

function openModal(kind) {''', 1)
    # Extend client defaults for settings wired to native iOS playback & appearance.
    html = html.replace(
        "    defaultPort: 48989,\n",
        """    defaultPort: 48989,
    colorRange: 'auto',
    swapGamepadFaceButtons: false,
    pictureInPicture: true,
""",
        1,
    )

    password_start = html.index("function submitAccessPassword()")
    password_end = html.index("function requestOwnerApproval()", password_start)
    password = html[password_start:password_end]
    password = password.replace("  state.pairing.busy = true;", """  if (!pwd) {
    state.pairing.error = '请输入安全密码';
    renderModal();
    document.getElementById('access-pwd-input')?.focus();
    return;
  }
  state.pairing.busy = true;""")
    html = html[:password_start] + password + html[password_end:]
    html = html.replace('id="access-pwd-input" type="password"',
                        'id="access-pwd-input" type="password" maxlength="2048"')
    form_start = html.index("function submitNewConn()")
    form_end = html.index("function openAppsModal(", form_start)
    form = html[form_start:form_end].replace("  closeModal();\n  if (native()) native().addManual(val);", """  if (val.length > 2048) {
    state.addressError = '地址或邀请链接过长';
    renderModal();
    return;
  }
  if (native()) native().addManual(val);""")
    html = html[:form_start] + form + html[form_end:]
    html = html.replace('id="new-conn-input" class="p-field"',
        'id="new-conn-input" class="p-field" inputmode="url" autocapitalize="none" autocomplete="off" autocorrect="off" spellcheck="false" maxlength="2048"')

    # Replace the Matte settings modals with the upgraded iOS/iPadOS grouped layout,
    # consistent 48989 default port labeling, and full client/office/gamepad controls.
    settings_start = html.index("  if (state.modal === 'settings') {")
    about_start = html.index("  if (state.modal === 'about') {", settings_start)
    quality_start = html.index("  if (state.modal === 'quality') {", about_start)
    modal_end = html.index("document.addEventListener('click'", quality_start)
    about_block = html[about_start:quality_start]
    ios_settings_block = """  if (state.modal === 'settings') {
    const s = state.settings;
    const defaultPort = s.defaultPort || 48989;
    const colorRangeLabel = s.colorRange === 'full' ? '完整色彩' : s.colorRange === 'limited' ? '受限色彩' : '自动色彩';
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>设置</h2>
        <button class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="openModal('quality')">
            ${ico('sliders', 19)}
            <span><strong>画面与编码</strong><small>${esc(s.resolution)} · ${esc(s.fps)} FPS · ${Math.round(s.bitrateKbps/1000)} Mbps · ${colorRangeLabel}</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openModal('input')">
            ${ico('mouse', 19)}
            <span><strong>输入与手柄</strong><small>${s.trackpad ? '触控板相对指针' : '直接触屏'} · ${s.swapGamepadFaceButtons ? '已交换 A/B·X/Y' : '标准手柄键位'}</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openModal('audio')">
            ${ico('volume', 19)}
            <span><strong>声音与超级屏</strong><small>${s.smartDisplay ? '智能超级屏开' : '使用主机当前屏'} · ${s.hostAudio ? '电脑端同步发声' : '仅设备发声'}</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>
        <div class="p-divider-label">外观与体验</div>
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>外观主题</div><small>支持浅色、深色或跟随系统</small></div>
            <select aria-label="外观主题" onchange="setMobileTheme(this.value)">
              <option value="light" ${getMobileTheme()==='light'?'selected':''}>浅色</option>
              <option value="dark" ${getMobileTheme()==='dark'?'selected':''}>深色</option>
              <option value="system" ${getMobileTheme()==='system'?'selected':''}>跟随系统</option>
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>透明效果</div><small>关闭后使用更实的雾面底色</small></div>
            <input class="p-switch" type="checkbox" aria-label="透明效果" ${s.transparent ? 'checked' : ''} onchange="setPref('matte_transparent', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>减少动态效果</div><small>减弱位移与缩放过渡</small></div>
            <input class="p-switch" type="checkbox" aria-label="减少动态效果" ${s.reducedMotion ? 'checked' : ''} onchange="setPref('matte_reduced_motion', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>后台画中画 (PiP)</div><small>切到后台或多任务分屏时保持悬浮串流窗口</small></div>
            <input class="p-switch" type="checkbox" aria-label="后台画中画" ${s.pictureInPicture !== false ? 'checked' : ''} onchange="setPref('checkbox_picture_in_picture', this.checked)">
          </div>
        </div>
        <div class="p-divider-label">网络与连接端口</div>
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>默认连接端口</div><small>PiuLink Host 标准端口，局域网与 P2P 自动协商</small></div>
            <span class="p-port-pill">${defaultPort}</span>
          </div>
        </div>
        <div class="p-divider-label">更多原生工具与设置</div>
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openFullSettings();">
            ${ico('settings2', 19)}
            <span><strong>全部高级串流与手柄设置</strong><small>完整编码、按键映射、虚拟手柄与无障碍设置</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openUpdates();">
            ${ico('arrowUpRight', 19)}
            <span><strong>检查整包更新</strong><small>当前版本 v${esc(s.version)} · 统一版本更新</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openLogs();">
            ${ico('terminal', 19)}
            <span><strong>查看与上传诊断日志</strong><small>排查连接问题并生成诊断报告</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>
        <div class="p-divider-label">开源项目与交流反馈</div>
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="openUrl('${COMMUNITY_LINKS.github}')">
            ${ico('star', 19)}
            <span><strong>GitHub 开源主页</strong><small>github.com/ATIpiu/PiuLink-Community</small></span>
            ${ico('arrowUpRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openUrl('${COMMUNITY_LINKS.community}')">
            ${ico('send', 19)}
            <span><strong>BUG 反馈与 QQ 交流群</strong><small>进入社区页获取交流群号与反馈指引</small></span>
            ${ico('arrowUpRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openModal('about')">
            ${ico('info', 19)}
            <span><strong>关于 PiuLink · 开源与交流</strong><small>v${esc(s.version)} · ATIPiu Labs · 博客与创作者频道</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>
      </div>
      <div class="p-modal-foot">
        <button class="p-btn p-primary" type="button" onclick="closeModal()">完成</button>
      </div>`;
    return;
  }

"""
    ios_submodals_block = """  if (state.modal === 'quality') {
    const s = state.settings;
    const mbps = Math.max(1, Math.round(s.bitrateKbps / 1000));
    const resolutions = ['1280x720','1920x1080','2560x1440','3840x2160'];
    const frameRates = ['30','60','90','120'].filter(rate => Number(rate) <= (s.maxFps || 120));
    if (s.resolution && !resolutions.includes(s.resolution)) resolutions.unshift(s.resolution);
    if (s.fps && !frameRates.includes(s.fps)) frameRates.unshift(s.fps);
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>画面与编码</h2>
        <button class="p-icon-button" aria-label="返回设置" type="button" onclick="openModal('settings')">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>目标分辨率</div></div>
            <select aria-label="目标分辨率" onchange="setPref('list_resolution', this.value)">
              ${resolutions.map(v => `<option value="${v}" ${s.resolution===v?'selected':''}>${v}</option>`).join('')}
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>帧率</div></div>
            <select aria-label="帧率" onchange="setPref('list_fps', this.value)">
              ${frameRates.map(v => `<option value="${v}" ${s.fps===v?'selected':''}>${v} FPS</option>`).join('')}
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>编码格式</div></div>
            <select aria-label="编码格式" onchange="setPref('video_format', this.value)">
              <option value="auto" ${s.videoFormat==='auto'?'selected':''}>自动</option>
              <option value="forceav1" ${s.videoFormat==='forceav1'?'selected':''}>AV1</option>
              <option value="forceh265" ${s.videoFormat==='forceh265'?'selected':''}>HEVC (H.265)</option>
              <option value="neverh265" ${s.videoFormat==='neverh265'?'selected':''}>H.264</option>
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>色彩范围</div><small>解决画面发灰或暗部细节发闷，办公/高分屏推荐完整或自动</small></div>
            <select aria-label="色彩范围" onchange="setPref('list_color_range', this.value)">
              <option value="auto" ${(s.colorRange||'auto')==='auto'?'selected':''}>自动</option>
              <option value="limited" ${s.colorRange==='limited'?'selected':''}>受限 (16–235)</option>
              <option value="full" ${s.colorRange==='full'?'selected':''}>完整 (0–255)</option>
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>动态自适应码率</div><small>随网络抖动自动调整传输码率</small></div>
            <input class="p-switch" type="checkbox" aria-label="动态自适应码率" ${s.autoBitrate ? 'checked' : ''} onchange="setPref('checkbox_auto_bitrate', this.checked)">
          </div>
          <div class="p-setting-slider-row">
            <div class="p-setting-slider-head"><span>码率上限</span><strong>${mbps} Mbps</strong></div>
            <input class="p-range" type="range" aria-label="码率上限" min="2" max="150" value="${mbps}" onchange="setPref('seekbar_bitrate_kbps', Number(this.value)*1000)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>启用 HDR</div><small>需要显示器与编码器支持</small></div>
            <input class="p-switch" type="checkbox" aria-label="启用 HDR" ${s.hdr ? 'checked' : ''} onchange="setPref('checkbox_enable_hdr', this.checked)">
          </div>
        </div>
      </div>
      <div class="p-modal-foot">
        <button class="p-btn p-primary" type="button" onclick="openModal('settings')">返回设置</button>
      </div>`;
    return;
  }

  if (state.modal === 'input') {
    const s = state.settings;
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>输入与手柄</h2>
        <button class="p-icon-button" aria-label="返回设置" type="button" onclick="openModal('settings')">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-divider-label" style="margin-top:4px;">触控与指针</div>
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>触控板相对指针</div><small>像笔记本触控板一样移动光标</small></div>
            <input class="p-switch" type="checkbox" aria-label="触控板相对指针" ${s.trackpad ? 'checked' : ''} onchange="setPref('checkbox_touchscreen_trackpad', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>绝对鼠标模式</div><small>适合远程桌面精确点击</small></div>
            <input class="p-switch" type="checkbox" aria-label="绝对鼠标模式" ${s.absMouse ? 'checked' : ''} onchange="setPref('checkbox_absolute_mouse_mode', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>本地硬件光标叠加</div><small>减少弱网环境下的指针拖影感</small></div>
            <input class="p-switch" type="checkbox" aria-label="本地硬件光标叠加" ${s.localCursor ? 'checked' : ''} onchange="setPref('checkbox_local_cursor', this.checked)">
          </div>
        </div>
        <div class="p-divider-label">手柄操控</div>
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>交换手柄 A/B 与 X/Y 键位</div><small>适配 Nintendo Switch 或日系布局手柄</small></div>
            <input class="p-switch" type="checkbox" aria-label="交换手柄键位" ${s.swapGamepadFaceButtons ? 'checked' : ''} onchange="setPref('checkbox_swap_gamepad_face_buttons', this.checked)">
          </div>
        </div>
      </div>
      <div class="p-modal-foot">
        <button class="p-btn p-primary" type="button" onclick="openModal('settings')">返回设置</button>
      </div>`;
    return;
  }

  if (state.modal === 'audio') {
    const s = state.settings;
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>声音与超级屏</h2>
        <button class="p-icon-button" aria-label="返回设置" type="button" onclick="openModal('settings')">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-modal-group">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>智能显示 / 虚拟超级屏</div><small>自动匹配客户端比例并隔离隐私桌面</small></div>
            <input class="p-switch" type="checkbox" aria-label="智能显示" ${s.smartDisplay ? 'checked' : ''} onchange="setPref('checkbox_smart_display', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>在被控端同时播放声音</div><small>串流期间电脑扬声器保持出声</small></div>
            <input class="p-switch" type="checkbox" aria-label="在被控端同时播放声音" ${s.hostAudio ? 'checked' : ''} onchange="setPref('checkbox_host_audio', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>实时性能浮层</div><small>在串流画面展示帧率、解码耗时与丢包</small></div>
            <input class="p-switch" type="checkbox" aria-label="实时性能浮层" ${s.perfOverlay ? 'checked' : ''} onchange="setPref('checkbox_enable_perf_overlay', this.checked)">
          </div>
        </div>
      </div>
      <div class="p-modal-foot">
        <button class="p-btn p-primary" type="button" onclick="openModal('settings')">返回设置</button>
      </div>`;
  }
}

"""
    html = html[:settings_start] + ios_settings_block + about_block + ios_submodals_block + html[modal_end:]

    html = html.replace(
        "function getMobileTheme() {\n"
        "  try { return localStorage.getItem('piulink_theme') || 'light'; } catch (e) { return 'light'; }\n"
        "}\n\n"
        "function setMobileTheme(val) {\n"
        "  const next = ['light', 'dark', 'system'].includes(val) ? val : 'light';\n"
        "  try { localStorage.setItem('piulink_theme', next); } catch (e) {}\n"
        "  applyThemeFlags();\n"
        "}",
        "function getMobileTheme() {\n"
        "  const saved = state && state.settings && state.settings.theme;\n"
        "  if (['light', 'dark', 'system'].includes(saved)) return saved;\n"
        "  try { return localStorage.getItem('piulink_theme') || 'light'; } catch (e) { return 'light'; }\n"
        "}\n\n"
        "function setMobileTheme(val) {\n"
        "  const next = ['light', 'dark', 'system'].includes(val) ? val : 'light';\n"
        "  state.settings.theme = next;\n"
        "  try { localStorage.setItem('piulink_theme', next); } catch (e) {}\n"
        "  applyThemeFlags();\n"
        "  setPref('matte_theme', next);\n"
        "}"
    )
    html = html.replace(
        "function setPref(key, val) {\n"
        "  if (native()) native().setPref(key, String(val));\n"
        "  loadSettingsFromNative();\n"
        "  renderModal();\n"
        "}",
        "function setPref(key, val) {\n"
        "  if (native()) native().setPref(key, String(val));\n"
        "  if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.piulink) return;\n"
        "  loadSettingsFromNative();\n"
        "  renderModal();\n"
        "}"
    )
    html = html.replace(
        "  const entry = state.appsCache[primary.uuid];\n"
        "  const now = Date.now();\n"
        "  if (entry && (entry.inFlight || (now - entry.fetchedAt < 45000))) return;",
        "  if (state.modal === 'apps' && state.apps.uuid === primary.uuid && state.apps.loading) return;\n"
        "  const entry = state.appsCache[primary.uuid];\n"
        "  const now = Date.now();\n"
        "  if (entry && (entry.inFlight || (now - entry.fetchedAt < 45000))) return;"
    )
    html = html.replace("function openAppsModal(uuid) {", """let matteAppsSequence = 0;
function openAppsModal(uuid) {
  const request = window.plBridgeInstance + '-' + ++matteAppsSequence;""")
    html = html.replace("search: '', uuid };",
                        "search: '', uuid, request };\n  state.appsCache[uuid] = { items: cachedItems, fetchedAt: cached ? cached.fetchedAt : 0, inFlight: true };")
    html = html.replace("if (native() && native().loadApps) native().loadApps(uuid);",
                        "if (native() && native().loadApps) native().loadApps(uuid, request);")
    html = html.replace("if (res.uuid && res.uuid !== state.apps.uuid) return;",
                        "if (res.uuid !== state.apps.uuid || (state.apps.request && res.request && res.request !== state.apps.request)) return;")
    html = html.replace("function triggerScanQr() {\n  closeModal();", "function triggerScanQr() {")
    html = html.replace(
        "  else if (act === 'open-remark') {\n"
        "    const dev = state.devices.find(x => x.uuid === uuid);\n"
        "    state.remarkInput = dev && dev.remark ? dev.remark : '';\n"
        "    openModal('edit_remark');\n"
        "  }",
        "  else if (act === 'open-remark') {\n"
        "    state.actionUuid = uuid;\n"
        "    const dev = state.devices.find(x => x.uuid && x.uuid.toLowerCase() === uuid.toLowerCase());\n"
        "    state.remarkInput = dev && dev.remark ? dev.remark : '';\n"
        "    openModal('edit_remark');\n"
        "  }"
    )
    html = html.replace(
        "function saveRemark() {\n"
        "  const el = document.getElementById('remark-input');\n"
        "  const val = el ? el.value : '';\n"
        "  if (native()) native().setRemark(state.actionUuid, val);\n"
        "  openModal('device_actions');\n"
        "  showToast('备注已更新');\n"
        "}",
        "function saveRemark() {\n"
        "  const el = document.getElementById('remark-input');\n"
        "  const val = (el ? el.value : '').trim();\n"
        "  const target = (state.actionUuid || '').toLowerCase();\n"
        "  const dev = state.devices.find(x => x.uuid && x.uuid.toLowerCase() === target);\n"
        "  if (dev) dev.remark = val;\n"
        "  if (native()) native().setRemark(state.actionUuid, val);\n"
        "  renderHome();\n"
        "  openModal('device_actions');\n"
        "  showToast('备注已更新');\n"
        "}"
    )
    html = html.replace(
        "function updateMatteAppResults() {\n"
        "  const results = document.getElementById('matte-app-results');\n"
        "  if (results) results.innerHTML = matteAppResults();\n"
        "  else if (state.modal === 'apps') renderModal();\n"
        "}",
        "function updateMatteAppResults() {\n"
        "  if (state.modal === 'apps') {\n"
        "    const needSearch = state.apps.items.filter(a => !isDesktopApp(a)).length > 6;\n"
        "    const hasSearch = !!document.querySelector('#p-modal .p-modal-body > input.p-field');\n"
        "    if (needSearch !== hasSearch) { renderModal(); return; }\n"
        "  }\n"
        "  const results = document.getElementById('matte-app-results');\n"
        "  if (results) results.innerHTML = matteAppResults();\n"
        "  else if (state.modal === 'apps') renderModal();\n"
        "}"
    )
    html = html.replace(
        "      if (state.modal === 'discovering') renderModal();",
        "      if (state.modal === 'discovering' || state.modal === 'device_actions') renderModal();"
    )
    preview_style = """
#piulink-app .p-top-new { width: 40px; padding: 0; justify-content: center; }
#piulink-app .p-lan-discover { width: auto; min-height: 38px; padding: 0 9px; white-space: nowrap; }
#piulink-app .p-glass-other-devices { margin-top: 12px; border: 1px solid rgba(255, 255, 255, .64); background: rgba(255, 255, 255, .32); }
#piulink-app .p-other-count { flex: none; color: var(--muted); }
#piulink-app .p-hero h1 { margin-bottom: 0; }
#piulink-app .p-hero-sub { margin-block: 5px 0; }
#piulink-app .p-hero-text { min-width: 0; }
#piulink-app .p-device-art[aria-hidden="true"] { cursor: default; }
#piulink-app button, #piulink-app [data-act] { touch-action: manipulation; -webkit-tap-highlight-color: transparent; }
#piulink-app .p-topbar-inner,
#piulink-app .p-home-inner { max-width: 820px; width: 100%; margin: 0 auto; }
#piulink-app .p-setting-copy { min-width: 0; flex: 1; }
#piulink-app .p-setting-row select { flex: none; min-width: 112px; max-width: 48%; }
#piulink-app .p-setting-slider-row { padding: 12px 0; border-bottom: 1px solid var(--line); }
#piulink-app .p-setting-slider-head { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
#piulink-app .p-port-pill {
  flex: none; padding: 4px 10px; border-radius: 999px;
  background: rgba(40, 83, 92, 0.12); color: var(--accent);
  font-size: 12.5px; font-weight: 650; font-variant-numeric: tabular-nums;
}
#piulink-app .p-tab.is-active {
  background: var(--piu-primary);
  color: var(--piu-on-primary);
  border-color: transparent;
}
#piulink-app .p-social-grid { align-items: stretch; }
#piulink-app .p-social-pill { height: 100%; }
#piulink-app .p-log-box {
  min-height: 110px; padding: 10px 12px; border-radius: 12px;
  background: var(--piu-input-bg); border: 1px solid var(--line);
  font-size: 12px; line-height: 1.55; color: var(--ink); overflow: auto;
}
#piulink-app .p-log-box:empty::before { content: '暂无日志输出'; color: var(--muted); }
#piulink-app #p-modal { max-height: 100%; }
#piulink-app.p-heavy-modal #p-modal {
  min-height: min(520px, 100%);
  max-height: 100%;
}
@media (min-width: 640px) {
  #piulink-app.p-heavy-modal #p-modal {
    max-width: 560px;
    height: min(680px, 100%);
  }
}
#piulink-app .p-more-pill { flex: none; }
@media (max-width: 430px) {
  #piulink-app .p-connect-button {
    min-width: 124px;
    flex: 1 1 auto;
    max-width: 196px;
    padding: 11px 14px;
  }
}
@media (max-width: 380px) {
  #piulink-app .p-connect-row { flex-wrap: wrap; }
}
#piulink-app {
  --accent: #234B53;
  --piu-primary: #234B53;
  --piu-on-primary: #FFFFFF;
}
#piulink-app[data-piu-theme="dark"] {
  --piu-bg: #0E151B;
  --ink: #F1F5F9;
  --muted: #8DA1B0;
  --line: rgba(255, 255, 255, 0.07);
  --accent: #8EC5D0;
  --piu-primary: #8EC5D0;
  --piu-on-primary: #0F1C22;
  --piu-glass-edge: rgba(255, 255, 255, 0.14);
}
#piulink-app[data-piu-theme="dark"] .p-tab.is-active {
  background: var(--piu-primary);
  color: var(--piu-on-primary);
}
#piulink-app[data-piu-theme="dark"] .p-more-pill {
  background: rgba(255, 255, 255, 0.08);
  border-color: rgba(255, 255, 255, 0.14);
  box-shadow: none;
  color: var(--ink);
}
#piulink-app[data-piu-theme="dark"] .p-more-pill:hover,
#piulink-app[data-piu-theme="dark"] .p-target-pill:hover,
#piulink-app[data-piu-theme="dark"] .p-app-chip:hover {
  background: rgba(255, 255, 255, 0.14);
}
#piulink-app[data-piu-theme="dark"] .p-glass-other-devices {
  background: rgba(255, 255, 255, 0.06);
  border-color: var(--piu-glass-edge);
}
#piulink-app[data-piu-theme="dark"] .p-status { color: #4ADE80; }
#piulink-app[data-piu-theme="dark"] .p-status.offline { color: var(--muted); }
#piulink-app[data-piu-theme="dark"] .p-status.pending { color: #FBBF24; }
#piulink-app[data-piu-theme="dark"] .p-form-error { color: #F87171; }
#piulink-app[data-piu-theme="dark"] .p-banner.p-error {
  background: rgba(248, 113, 113, 0.16);
  border-color: rgba(248, 113, 113, 0.30);
  color: #F87171;
}
#piulink-app[data-piu-theme="dark"] .p-modal-foot {
  border-top-color: var(--line);
  background: rgba(16, 27, 32, 0.44);
}
#piulink-app[data-piu-theme="dark"] .p-social-pill,
#piulink-app[data-piu-theme="dark"] .p-about-card,
#piulink-app[data-piu-theme="dark"] .p-banner {
  background: rgba(255, 255, 255, 0.06);
  border-color: var(--piu-glass-edge);
  box-shadow: none;
  color: var(--ink);
}
#piulink-app[data-piu-theme="dark"] .p-social-pill:hover,
#piulink-app[data-piu-theme="dark"] .p-list-item:hover {
  background: rgba(255, 255, 255, 0.11);
}
#piulink-app[data-piu-theme="dark"] .p-list-item.is-danger {
  color: #f6b2ab;
  background: rgba(163, 76, 73, 0.22);
}
#piulink-app[data-piu-theme="dark"] .p-switch { background: rgba(255, 255, 255, 0.22); }
#piulink-app[data-piu-theme="dark"] .p-switch:checked { background: var(--piu-primary); }
#piulink-app[data-piu-theme="dark"] .p-switch:checked::after { background: var(--piu-on-primary); }
#piulink-app[data-piu-theme="dark"] .p-port-pill {
  background: rgba(144, 195, 205, 0.16);
  color: var(--accent);
}
@media (prefers-color-scheme: dark) {
  #piulink-app[data-piu-theme="system"] .p-fold-cool { background: linear-gradient(118deg, #132c34 10%, #1d3c46 52%, #244650 92%); }
  #piulink-app[data-piu-theme="system"] .p-fold-light { background: linear-gradient(145deg, #1a2d34 20%, #23383f 65%, #16242a 100%); }
  #piulink-app[data-piu-theme="system"] .p-fold-warm { background: linear-gradient(120deg, #17272d 0%, #242d2c 52%, #1d2528 95%); }
  #piulink-app[data-piu-theme="system"] .p-glass-screen {
    border-color: #7c929a;
    background: linear-gradient(155deg, #324c57 0%, #1c3039 58%, #253d47 100%);
    box-shadow: 0 0 0 1px rgba(255,255,255,.14), 0 12px 24px rgba(0,0,0,.35);
  }
  #piulink-app[data-piu-theme="system"] .p-tab.is-active {
    background: var(--piu-primary);
    color: var(--piu-on-primary);
  }
  #piulink-app[data-piu-theme="system"] .p-more-pill,
  #piulink-app[data-piu-theme="system"] .p-target-pill {
    background: rgba(255, 255, 255, 0.08);
    border-color: rgba(255, 255, 255, 0.14);
    box-shadow: none;
    color: var(--ink);
  }
  #piulink-app[data-piu-theme="system"] .p-more-pill:hover,
  #piulink-app[data-piu-theme="system"] .p-target-pill:hover,
  #piulink-app[data-piu-theme="system"] .p-app-chip:hover {
    background: rgba(255, 255, 255, 0.14);
  }
  #piulink-app[data-piu-theme="system"] .p-target-pill.is-running {
    background: rgba(20, 184, 166, 0.16);
    border-color: rgba(45, 212, 191, 0.36);
    color: #5eead4;
  }
  #piulink-app[data-piu-theme="system"] .p-target-count {
    background: rgba(255, 255, 255, 0.12);
    color: var(--muted);
  }
  #piulink-app[data-piu-theme="system"] .p-launcher-running {
    background: rgba(20, 184, 166, 0.14);
    border-color: rgba(45, 212, 191, 0.28);
  }
  #piulink-app[data-piu-theme="system"] .p-launcher-tag {
    background: rgba(20, 184, 166, 0.18);
    color: #5eead4;
  }
  #piulink-app[data-piu-theme="system"] .p-app-chip {
    background: rgba(255, 255, 255, 0.06);
    border-color: rgba(255, 255, 255, 0.1);
    box-shadow: none;
  }
  #piulink-app[data-piu-theme="system"] .p-app-chip.is-running {
    background: rgba(20, 184, 166, 0.16);
    border-color: rgba(45, 212, 191, 0.35);
  }
  #piulink-app[data-piu-theme="system"] .p-app-chip-ico {
    background: rgba(255, 255, 255, 0.1);
  }
  #piulink-app[data-piu-theme="system"] .p-glass-other-devices {
    background: rgba(255, 255, 255, 0.06);
    border-color: var(--piu-glass-edge);
  }
  #piulink-app[data-piu-theme="system"] .p-status { color: #4ADE80; }
  #piulink-app[data-piu-theme="system"] .p-status.offline { color: var(--muted); }
  #piulink-app[data-piu-theme="system"] .p-status.pending { color: #FBBF24; }
  #piulink-app[data-piu-theme="system"] .p-form-error { color: #F87171; }
  #piulink-app[data-piu-theme="system"] .p-banner.p-error {
    background: rgba(248, 113, 113, 0.16);
    border-color: rgba(248, 113, 113, 0.30);
    color: #F87171;
  }
  #piulink-app[data-piu-theme="system"] .p-modal-foot {
    border-top-color: var(--line);
    background: rgba(16, 27, 32, 0.44);
  }
  #piulink-app[data-piu-theme="system"] .p-social-pill,
  #piulink-app[data-piu-theme="system"] .p-about-card,
  #piulink-app[data-piu-theme="system"] .p-banner {
    background: rgba(255, 255, 255, 0.06);
    border-color: var(--piu-glass-edge);
    box-shadow: none;
    color: var(--ink);
  }
  #piulink-app[data-piu-theme="system"] .p-social-pill:hover,
  #piulink-app[data-piu-theme="system"] .p-list-item:hover {
    background: rgba(255, 255, 255, 0.11);
  }
  #piulink-app[data-piu-theme="system"] .p-list-item.is-danger {
    color: #f6b2ab;
    background: rgba(163, 76, 73, 0.22);
  }
  #piulink-app[data-piu-theme="system"] .p-switch { background: rgba(255, 255, 255, 0.22); }
  #piulink-app[data-piu-theme="system"] .p-switch:checked { background: var(--piu-primary); }
  #piulink-app[data-piu-theme="system"] .p-switch:checked::after { background: var(--piu-on-primary); }
  #piulink-app[data-piu-theme="system"] .p-port-pill {
    background: rgba(144, 195, 205, 0.16);
    color: var(--accent);
  }
  #piulink-app[data-piu-theme="system"] #p-window::before { background: radial-gradient(circle at 22% 18%, #16222B 0%, #0E151B 70%); }
  #piulink-app[data-piu-theme="system"] #p-modal { background: rgba(28, 37, 44, 0.88); -webkit-backdrop-filter: blur(28px); backdrop-filter: blur(28px); border-color: rgba(255, 255, 255, 0.18); color: #F1F5F9; }
  #piulink-app[data-piu-theme="system"] .p-modal-group,
  #piulink-app[data-piu-theme="system"] .p-hero-card-mobile { background: rgba(24, 32, 38, 0.74); -webkit-backdrop-filter: blur(32px); backdrop-filter: blur(32px); border-color: rgba(255, 255, 255, 0.14); color: #F1F5F9; }
  #piulink-app[data-piu-theme="system"] .p-field,
  #piulink-app[data-piu-theme="system"] select { background: rgba(18, 30, 36, 0.86); color: var(--ink); border-color: var(--piu-glass-edge); }
  #piulink-app[data-piu-theme="system"] .p-brand-btn,
  #piulink-app[data-piu-theme="system"] .p-top-icon,
  #piulink-app[data-piu-theme="system"] .p-top-new,
  #piulink-app[data-piu-theme="system"] .p-secondary { background: rgba(255, 255, 255, 0.08); color: var(--ink); border-color: var(--piu-glass-edge); }
  #piulink-app.p-solid[data-piu-theme="system"] #p-window::before { background: #142228; }
  #piulink-app.p-solid[data-piu-theme="system"] #p-modal { background: #1c2d34; }
  #piulink-app.p-solid[data-piu-theme="system"] .p-modal-group,
  #piulink-app.p-solid[data-piu-theme="system"] .p-hero-card-mobile { background: #22343c; }
}
#piulink-app.p-solid[data-piu-theme="dark"] #p-window::before { background: #142228; }
#piulink-app.p-solid[data-piu-theme="dark"] #p-modal { background: #1c2d34; }
#piulink-app.p-solid[data-piu-theme="dark"] .p-modal-group,
#piulink-app.p-solid[data-piu-theme="dark"] .p-hero-card-mobile { background: #22343c; }
/* Plan B L4 Top Toast Pill (2.2s, non-blocking) and safe-area modal inset */
@keyframes p-toast-in {
  from { opacity: 0; transform: translate(-50%, -12px); }
  to { opacity: 1; transform: translate(-50%, 0); }
}
#piulink-app #p-toast {
  top: max(14px, env(safe-area-inset-top, 14px));
  bottom: auto;
  border-radius: 999px;
  min-height: 34px;
  padding: 6px 16px;
  background: rgba(20, 28, 34, 0.72);
  -webkit-backdrop-filter: blur(20px);
  backdrop-filter: blur(20px);
  border: 1px solid rgba(255, 255, 255, 0.12);
  color: #F1F5F9;
  pointer-events: none;
  animation: p-toast-in .18s both;
}
#piulink-app #p-overlay {
  padding-top: max(12px, calc(10px + var(--safe-top, env(safe-area-inset-top, 0px))));
  padding-bottom: max(14px, calc(14px + var(--safe-bottom, env(safe-area-inset-bottom, 0px))));
  padding-left: max(10px, env(safe-area-inset-left, 0px));
  padding-right: max(10px, env(safe-area-inset-right, 0px));
}
#piulink-app #p-topbar,
#piulink-app #p-home-scroll {
  padding-left: max(18px, env(safe-area-inset-left, 0px));
  padding-right: max(18px, env(safe-area-inset-right, 0px));
}
@media (prefers-reduced-motion: reduce) {
  #piulink-app *, #piulink-app *::before, #piulink-app *::after {
    animation: none !important; transition: none !important;
  }
}
@media (prefers-reduced-transparency: reduce) {
  #piulink-app #p-window::before, #piulink-app #p-modal, #piulink-app .p-glass-screen {
    -webkit-backdrop-filter: none !important; backdrop-filter: none !important;
  }
}
"""
    return html.replace("</style>", preview_style + "</style>", 1)



def add_matte_resource(repo: Path, checkout: Path, app_store: bool = False) -> None:
    source = repo / CANONICAL
    if source.is_file():
        html = source.read_text(encoding="utf-8")
    else:
        # The Apple-only sparse checkout omits Android's file from the worktree.
        html = subprocess.check_output(
            ["git", "-C", str(repo), "show", f"HEAD:{CANONICAL.as_posix()}"]
        ).decode("utf-8")
    html = apply_glass_preview(html)
    if app_store:
        html, removed = re.subn(
            r'\s*<button\b[^>]*openUpdates\(\)[^>]*>.*?</button>',
            "",
            html,
            flags=re.DOTALL,
        )
        if removed == 0:
            raise ValueError("Could not locate in-app update button in Matte UI for App Store build")
    # Android interpolates untrusted device/app fields into inline event handlers.
    # Keep their labels unchanged while protecting the JavaScript string boundary.
    helper = r"""function iosMatteArg(s) {
  return esc(JSON.stringify(String(s || '')).replace(/'/g, '\u0027'));
}
"""
    anchor = "function native()"
    if html.count(anchor) != 1:
        raise ValueError("Could not identify the Matte bridge anchor")
    html = html.replace(anchor, helper + "\n" + anchor)
    html = html.replace('          <button class="p-list-item" type="button" onclick="modalAction(${iosMatteArg(d.uuid)}, \'apps\')">', '          <button class="p-list-item" type="button" data-act="open-apps"')
    # Android now uses data-act delegation cleanly without inline handler interpolation;
    # keep helper guard for any inline string interpolation if reintroduced later.
    pattern = r"'\${esc\((.*?)\)}'"
    html, _ = re.subn(pattern, rf"${{iosMatteArg(\1)}}", html)
    # Compact icon buttons need their own labels for VoiceOver and keyboard navigation.
    if 'class="p-top-new" type="button"' in html and 'class="p-top-new" type="button" aria-label=' not in html:
        html = html.replace('class="p-top-new" type="button"', 'class="p-top-new" aria-label="新连接" type="button"')
    html = html.replace('class="p-icon-button" type="button" onclick="closeModal()"',
                        'class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()"')
    html = html.replace('class="p-icon-button" type="button" onclick="openModal(\'device_actions\')"',
                        'class="p-icon-button" aria-label="返回" type="button" onclick="openModal(\'device_actions\')"')
    (checkout / "Limelight" / RESOURCE).write_text(html, encoding="utf-8")
    project = checkout / "Moonlight.xcodeproj" / "project.pbxproj"
    content = project.read_text()
    if RESOURCE in content:
        return
    content = content.replace("/* Begin PBXBuildFile section */", """/* Begin PBXBuildFile section */
        504C4D415454450000000001 /* PiuLinkMatte.html in Resources */ = {isa = PBXBuildFile; fileRef = 504C4D415454450000000002 /* PiuLinkMatte.html */; };""")
    content = content.replace("/* Begin PBXFileReference section */", """/* Begin PBXFileReference section */
        504C4D415454450000000002 /* PiuLinkMatte.html */ = {isa = PBXFileReference; lastKnownFileType = text.html; path = Limelight/PiuLinkMatte.html; sourceTree = SOURCE_ROOT; };""")
    resource_anchor = "FB290E7919B37D81004C83CF /* iPad.storyboard in Resources */,"
    if content.count(resource_anchor) != 1:
        raise ValueError("Could not identify the iOS resources phase")
    content = content.replace(resource_anchor, resource_anchor + "\n\t\t\t\t504C4D415454450000000001 /* PiuLinkMatte.html in Resources */,")
    project.write_text(content)


if __name__ == "__main__":
    app_store = "--app-store" in sys.argv[2:]
    add_matte_resource(Path(__file__).resolve().parents[2], Path(sys.argv[1]).resolve(), app_store=app_store)
