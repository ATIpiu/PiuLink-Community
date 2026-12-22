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
    maxFps: 120,
    colorRange: 'auto',
    audioChannel: '2.0',
    escPassthrough: true,
    portraitSuperScreen: false,
    streamBottomBar: true,
    bottomShortcutMode: 'bottom_lifted',
    streamHandleAutoDim: true,
    rightDockVisible: true,
    leftHandleHidden: false,
    nativeMultiTouch: false,
    oscRightStickMouseLook: false,
    autoBitrateMode: 'balanced',
    touchpadSpeed: '1.0',
    btMouseSupport: false,
    autoTextKeyboard: true,
    onscreenControls: 0,
    multiController: true,
    swapGamepadFaceButtons: false,
    hostGamepadMode: 'host',
    hostMicBackend: 'host',
    optimizeGames: true,
    framePacing: false,
    holdLossQuality: true,
    saveMeteredData: false,
    disableWarnings: false,
    pictureInPicture: true,
    backgroundTimeout: '15',
    directInviteNetwork: true,
    reducedMotion: false,
    theme: 'light',
""",
        1,
    )
    # Match V6.6 mobile home bottom status strip (16_mobile_home_pcview_v3.jpg):
    # "✓ 本机自查正常 (VideoToolbox 硬解) · 上传日志反馈"
    html = html.replace(
        """      <div class="p-mobile-feedback-row">
        <button class="p-btn p-secondary p-feedback-pill pl-interactive" type="button" onclick="if(native()) native().openLogs();">${ico('upload', 15)}<span>上传日志反馈</span></button>
      </div>""",
        """      <div class="p-mobile-feedback-row">
        <div class="p-ios-home-status">
          <button class="p-ios-selfcheck-btn" type="button" onclick="openModal('ios_self_check')"><span class="p-ios-check-ok">✓</span><span>本机自查正常 (VideoToolbox 硬解)</span></button>
          <span aria-hidden="true">·</span>
          <button type="button" onclick="if(native()) native().openLogs();"><span>上传日志反馈</span></button>
        </div>
      </div>""",
        1,
    )
    # 1-tap direct entry into flat Matte settings (zero double-jump to native settings!).
    html = html.replace(
        """function openSettings() {
  if (native() && typeof native().openFullSettings === 'function') {
    native().openFullSettings();
    return;
  }
  loadSettingsFromNative();
  state.customPortDraftEnabled = state.settings.customPort > 0;
  state.customPortDraftValue = String(state.settings.customPort > 0 ? state.settings.customPort : (state.settings.defaultPort || 48989));
  openModal('settings');
}""",
        """function openSettings() {
  loadSettingsFromNative();
  state.iosSettingsTab = 'video';
  state.customPortDraftEnabled = state.settings.customPort > 0;
  state.customPortDraftValue = String(state.settings.customPort > 0 ? state.settings.customPort : (state.settings.defaultPort || 48989));
  openModal('settings');
}""",
        1,
    )
    html = html.replace(
        "state.toastTimer = setTimeout(() => { el.style.display = 'none'; }, 2800);",
        "state.toastTimer = setTimeout(() => { el.style.display = 'none'; }, 2200);",
        1,
    )

    html = html.replace(
        'id="access-pwd-input" type="${p.showPwd ? \'text\' : \'password\'}"',
        'id="access-pwd-input" type="${p.showPwd ? \'text\' : \'password\'}" maxlength="2048"',
    )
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
    const activeTab = ['video', 'input', 'audio', 'connect'].includes(state.iosSettingsTab) ? state.iosSettingsTab : 'video';
    const defaultPort = s.defaultPort || 48989;
    const maxFps = Number(s.maxFps || 120);
    const mbps = Math.max(2, Math.round((s.bitrateKbps || 20000) / 1000));
    const curRes = String(s.resolution || 'auto');
    const presetRes = ['auto', '1920x1080', '2560x1440', '3840x2160'];
    const isCustomRes = !presetRes.includes(curRes);
    const curFpsRaw = String(s.fps || '60');
    const isCustomFps = !['30', '60', '90', '120'].includes(curFpsRaw);
    const curFps = curFpsRaw;
    const curChan = String(s.audioChannel || '2.0');
    const curBitrateMode = ['smooth', 'balanced', 'quality'].includes(s.autoBitrateMode) ? s.autoBitrateMode : 'balanced';
    const curCodec = ['auto', 'forceav1', 'forceh265', 'neverh265'].includes(s.videoFormat) ? s.videoFormat : 'auto';
    const touchMode = s.trackpad === false ? 'direct' : 'trackpad';
    const curSpeed = ['0.5', '0.75', '1.0', '1.25', '1.5', '2.0'].includes(String(s.touchpadSpeed)) ? String(s.touchpadSpeed) : '1.0';
    const curHostMic = ['host', 'wasapi', 'usbip'].includes(s.hostMicBackend) ? s.hostMicBackend : 'host';
    const curBgTimeout = ['5', '10', '15', '30', '0'].includes(String(s.backgroundTimeout)) ? String(s.backgroundTimeout) : '15';
    const shortcutLabel = s.bottomShortcutMode === 'off' ? '已关闭' : (s.bottomShortcutMode === 'top_dock' ? '顶部吸附' : '底部抬升避让');
    const gamepadLevelLabel = Number(s.onscreenControls || 0) > 0 ? '虚拟手柄已开' : '外接与模拟手柄';
    const pillRow = (items, current, onSelect) =>
      `<div class="p-flat-seg">${items.map(([val, lbl]) =>
        `<button type="button" class="p-flat-seg-btn${String(current) === String(val) ? ' is-active' : ''}" onclick="${onSelect}('${val}')">${lbl}</button>`
      ).join('')}</div>`;
    modal.innerHTML = `
      <div class="p-modal-head p-flat-settings-head">
        <button class="p-flat-back-btn" aria-label="返回主页" type="button" onclick="closeModal()">←</button>
        <div class="p-ios-head-title"><span>设置</span>${s.version ? `<span class="p-ios-ver-pill">v${esc(s.version)}</span>` : ''}</div>
        <span style="width:28px" aria-hidden="true"></span>
      </div>
      <div class="p-ios-status-card" role="region" aria-label="iOS 设备自查状态">
        <div class="p-ios-status-pills">
          <span><span class="p-ios-check-ok">✓</span>VideoToolbox 硬解</span>
          <span><span class="p-ios-check-ok">✓</span>本地网络权限</span>
          <span><span class="p-ios-check-ok">${s.pictureInPicture !== false ? '✓' : '○'}</span>${s.pictureInPicture !== false ? '画中画就绪' : '画中画已关'}</span>
        </div>
        <button type="button" class="p-ios-check-link" onclick="openModal('ios_self_check')">自查 ${ico('chevronRight', 14)}</button>
      </div>
      <div class="p-flat-tabs" role="tablist" aria-label="设置分类">
        ${[['video','画面'],['input','操控'],['audio','音频'],['connect','连接']].map(([k, lbl]) =>
          `<button type="button" role="tab" aria-selected="${activeTab===k}" class="p-flat-tab${activeTab===k?' is-active':''}" onclick="state.iosSettingsTab='${k}'; renderModal();">${lbl}</button>`
        ).join('')}
      </div>
      <div class="p-modal-body p-flat-settings-body">
        ${activeTab === 'video' ? `
        <div class="p-flat-card">
          <div class="p-flat-card-label">分辨率 · ${curRes === 'auto' ? '原生无损对齐' : esc(curRes)}</div>
          ${pillRow([['auto','跟随主机'],['1920x1080','1080p'],['2560x1440','2K'],['3840x2160','4K'],['__custom__','自定义']], isCustomRes ? '__custom__' : curRes, 'setIosResolution')}
          <div id="ios-custom-res-row" class="p-custom-res-row" style="display:${isCustomRes?'flex':'none'};">
            <input id="ios-custom-res-w" class="p-custom-res-input" type="number" min="320" max="8192" step="2" value="${esc((curRes.includes('x') ? curRes.split('x')[0] : '1920'))}" placeholder="宽" />
            <span class="p-custom-res-sep">×</span>
            <input id="ios-custom-res-h" class="p-custom-res-input" type="number" min="240" max="8192" step="2" value="${esc((curRes.includes('x') ? curRes.split('x')[1] : '1080'))}" placeholder="高" />
            <button type="button" class="p-btn p-primary p-custom-res-apply" onclick="applyIosCustomResolution()">应用</button>
          </div>
          <div id="ios-custom-res-err" class="p-form-error" style="display:none;font-size:12px;margin-top:6px;"></div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">${maxFps >= 120 ? 'ProMotion 帧率 (最高 120 FPS)' : '目标帧率 (FPS)'} · ${esc(curFps)} FPS</div>
          ${pillRow([['30','30'],['60','60'],['90','90'],['120','120'],['__custom__','自定义']], isCustomFps ? '__custom__' : curFps, 'setIosFps')}
          <div id="ios-custom-fps-row" class="p-custom-res-row" style="display:${isCustomFps?'flex':'none'};">
            <input id="ios-custom-fps-val" class="p-custom-res-input" type="number" min="24" max="240" step="1" value="${esc(curFps)}" placeholder="FPS (24–240)" />
            <span class="p-custom-res-sep">FPS</span>
            <button type="button" class="p-btn p-primary p-custom-res-apply" onclick="applyIosCustomFps()">应用</button>
          </div>
          <div id="ios-custom-fps-err" class="p-form-error" style="display:none;font-size:12px;margin-top:6px;"></div>
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>智能超级屏</div><div class="p-setting-sub">自动切换虚拟屏并熄灭被控端屏幕</div></div>
            <input class="p-switch" type="checkbox" aria-label="智能超级屏" ${s.smartDisplay !== false ? 'checked' : ''} onchange="setPref('checkbox_smart_display', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>竖屏超级屏</div><div class="p-setting-sub">竖屏握持时匹配纵向虚拟桌面比例</div></div>
            <input class="p-switch" type="checkbox" aria-label="竖屏超级屏" ${s.portraitSuperScreen ? 'checked' : ''} onchange="state.settings.portraitSuperScreen=this.checked; setPref('checkbox_portrait_super_screen', this.checked)">
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row" style="padding-bottom:8px;border-bottom:0">
            <div class="p-setting-copy"><div>动态码率</div><div class="p-setting-sub">${s.autoBitrate !== false ? '按网络波动自动调节码率' : '使用下方固定视频码率'}</div></div>
            <input class="p-switch" type="checkbox" aria-label="动态码率" ${s.autoBitrate !== false ? 'checked' : ''} onchange="setPref('checkbox_auto_bitrate', this.checked)">
          </div>
          ${s.autoBitrate !== false ? `
          <div style="margin-bottom:8px;">
            ${pillRow([['quality','画质优先'],['balanced','均衡'],['smooth','流畅优先']], curBitrateMode, 'setIosAutoBitrateMode')}
          </div>` : ''}
          <div class="p-flat-slider-row">
            <input class="p-range" type="range" aria-label="${s.autoBitrate !== false ? '最高码率上限' : '固定视频码率'}" min="2" max="150" value="${mbps}" oninput="this.nextElementSibling.textContent=this.value+' Mbps'" onchange="setPref('seekbar_bitrate_kbps', Number(this.value)*1000)">
            <strong class="p-flat-slider-val">${mbps} Mbps</strong>
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">视频编码 · Metal / VideoToolbox 硬解</div>
          ${pillRow([['auto','自动'],['forceav1','AV1'],['forceh265','HEVC'],['neverh265','H.264']], curCodec, 'setIosCodec')}
        </div>
        <div class="p-flat-card p-flat-card-link">
          <button class="p-list-item" type="button" onclick="openModal('ios_advanced_video')">
            <span><strong>进阶画质与监控（HDR · 色彩范围 · HUD）</strong><small>${s.hdr ? 'HDR 已开' : 'HDR 关'} · 色彩 ${s.colorRange === 'full' ? '完整' : s.colorRange === 'limited' ? '受限' : '自动'} · ${s.hudMode === 'detailed' ? 'HUD 详细·日志' : (s.hudMode === 'simple' || s.perfOverlay) ? 'HUD 简洁' : 'HUD 关'}</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>` : ''}
        ${activeTab === 'input' ? `
        <div class="p-flat-card">
          <div class="p-flat-card-label">触控模式</div>
          ${pillRow([['trackpad','触控板'],['direct','直接触控']], touchMode, 'setIosTouchMode')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">触控板指针速度</div>
          ${pillRow([['0.5','0.5×'],['0.75','0.75×'],['1.0','1.0×'],['1.25','1.25×'],['1.5','1.5×'],['2.0','2.0×']], curSpeed, 'setIosTouchpadSpeed')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>低延迟本地光标</div><div class="p-setting-sub">本地即时渲染指针，消除远程拖影</div></div>
            <input class="p-switch" type="checkbox" aria-label="低延迟本地光标" ${s.localCursor ? 'checked' : ''} onchange="setPref('checkbox_local_cursor', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>外接蓝牙鼠标支持</div><div class="p-setting-sub">启用 iPadOS / iOS 外接鼠标指针透传</div></div>
            <input class="p-switch" type="checkbox" aria-label="外接蓝牙鼠标支持" ${s.btMouseSupport ? 'checked' : ''} onchange="setPref('checkbox_bt_mouse_support', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>原生多点触控直通</div><div class="p-setting-sub">直接向被控端透传多指触控事件（支持双指缩放与手势）</div></div>
            <input class="p-switch" type="checkbox" aria-label="原生多点触控直通" ${s.nativeMultiTouch ? 'checked' : ''} onchange="state.settings.nativeMultiTouch=this.checked; setPref('checkbox_native_multi_touch', this.checked)">
          </div>
        </div>
        <div class="p-flat-card p-flat-card-link">
          <button class="p-list-item" type="button" onclick="openModal('ios_shortcuts')">
            <span><strong>快捷键栏与外置键盘</strong><small>${shortcutLabel} · Esc 透传 · 文本框自动弹键盘</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openModal('ios_gamepad')">
            <span><strong>手柄与虚拟按键</strong><small>${gamepadLevelLabel} · ${s.multiController !== false ? '支持多手柄' : '单手柄'}</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="if(native()&&native().openGestureGuide) native().openGestureGuide();">
            <span><strong>触控手势说明</strong><small>查看触控板与直接触控手势操作指南</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>` : ''}
        ${activeTab === 'audio' ? `
        <div class="p-flat-card">
          <div class="p-flat-card-label">环绕声道设置</div>
          ${pillRow([['2.0','2.0 立体声'],['5.1','5.1 环绕'],['7.1','7.1 环绕']], curChan, 'setIosAudioChannel')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">两端同时播放声音</div>
          ${pillRow([['client','仅本机发声'],['both','两端同时发声']], s.hostAudio ? 'both' : 'client', 'setIosHostAudioMode')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">主机麦克风后端</div>
          ${pillRow([['host','跟随主机'],['wasapi','WASAPI'],['usbip','USB/IP']], curHostMic, 'setIosHostMicBackend')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>主机游戏画质优化 (SOPS)</div><div class="p-setting-sub">允许兼容主机按串流参数自动优化游戏分辨率</div></div>
            <input class="p-switch" type="checkbox" aria-label="主机游戏画质优化" ${s.optimizeGames !== false ? 'checked' : ''} onchange="setPref('checkbox_enable_sops', this.checked)">
          </div>
        </div>` : ''}
        ${activeTab === 'connect' ? `
        <div class="p-divider-label">外观与体验</div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">外观主题</div>
          ${pillRow([['light','浅色'],['dark','深色'],['system','跟随系统']], getMobileTheme(), 'setMobileTheme')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>透明效果</div><div class="p-setting-sub">开启雾面毛玻璃材质，关闭更省电</div></div>
            <input class="p-switch" type="checkbox" aria-label="透明效果" ${s.transparent ? 'checked' : ''} onchange="setPref('matte_transparent', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>减少动态效果</div><div class="p-setting-sub">减弱弹窗过渡与位移动画</div></div>
            <input class="p-switch" type="checkbox" aria-label="减少动态效果" ${s.reducedMotion ? 'checked' : ''} onchange="setPref('matte_reduced_motion', this.checked)">
          </div>
        </div>
        <div class="p-divider-label">后台与网络</div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>后台画中画 (PiP)</div><div class="p-setting-sub">切到其他 App 时以小窗保持不断连</div></div>
            <input class="p-switch" type="checkbox" aria-label="后台画中画" ${s.pictureInPicture !== false ? 'checked' : ''} onchange="setPref('checkbox_picture_in_picture', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>后台自动断开时间</div></div>
            <select aria-label="后台自动断开时间" onchange="setPref('list_background_timeout', this.value)">
              <option value="5" ${curBgTimeout==='5'?'selected':''}>5 分钟</option>
              <option value="10" ${curBgTimeout==='10'?'selected':''}>10 分钟</option>
              <option value="15" ${curBgTimeout==='15'?'selected':''}>15 分钟</option>
              <option value="30" ${curBgTimeout==='30'?'selected':''}>30 分钟</option>
              <option value="0" ${curBgTimeout==='0'?'selected':''}>始终保持</option>
            </select>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>直连网络优化</div><div class="p-setting-sub">优先尝试 P2P 直连邀请路线降低延迟</div></div>
            <input class="p-switch" type="checkbox" aria-label="直连网络优化" ${s.directInviteNetwork !== false ? 'checked' : ''} onchange="setPref('checkbox_direct_invite_network', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>默认连接端口</div></div>
            <span class="p-port-pill">${defaultPort}</span>
          </div>
        </div>
        <div class="p-divider-label">安全与诊断</div>
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="openModal('ios_self_check')">
            ${ico('check', 19)}
            <span><strong>设备状态自查</strong><small>VideoToolbox 硬解 · 本地网络权限 · 画中画就绪</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openFullSettings();">
            ${ico('key', 19)}
            <span><strong>锁屏无感唤醒（自动解锁）</strong><small>为已配对主机配置安全解锁与完整设置</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openLogs();">
            ${ico('terminal', 19)}
            <span><strong>查看与上传诊断日志</strong><small>排查连接问题并生成脱敏诊断报告</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>
        <div class="p-divider-label">更新与帮助</div>
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openUpdates();">
            ${ico('arrowUpRight', 19)}
            <span><strong>检查整包更新</strong><small>当前版本 v${esc(s.version)} · 统一版本更新</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openTailscale();">
            ${ico('globe', 19)}
            <span><strong>Tailscale 异地组网</strong><small>下载并配置安全私有虚拟内网</small></span>
            ${ico('arrowUpRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openSetupWizard();">
            ${ico('info', 19)}
            <span><strong>连接指南与新手引导</strong><small>快速排查配对、局域网与远程直连</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openUrl('${COMMUNITY_LINKS.github}')">
            ${ico('star', 19)}
            <span><strong>GitHub 开源主页</strong><small>github.com/ATIpiu/PiuLink-Community</small></span>
            ${ico('arrowUpRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="openModal('about')">
            ${ico('info', 19)}
            <span><strong>关于 PiuLink · 开源与交流</strong><small>v${esc(s.version)} · ATIPiu Labs</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>` : ''}
      </div>`;
    return;
  }

  if (state.modal === 'ios_advanced_video') {
    const s = state.settings;
    const pillRow = (items, current, onSelect) =>
      `<div class="p-flat-seg">${items.map(([val, lbl]) =>
        `<button type="button" class="p-flat-seg-btn${String(current) === String(val) ? ' is-active' : ''}" onclick="${onSelect}('${val}')">${lbl}</button>`
      ).join('')}</div>`;
    modal.innerHTML = `
      <div class="p-modal-head p-flat-settings-head">
        <button class="p-flat-back-btn" aria-label="返回设置" type="button" onclick="state.iosSettingsTab='video'; openModal('settings');">← <span>进阶画质与监控</span></button>
      </div>
      <div class="p-modal-body p-flat-settings-body">
        <div class="p-flat-card">
          <div class="p-flat-card-label">画面流畅度模式</div>
          ${pillRow([['low_latency','低延迟优先'],['smooth','丝滑帧步调']], s.framePacing ? 'smooth' : 'low_latency', 'setIosFramePacing')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">色彩范围</div>
          ${pillRow([['auto','自动'],['limited','受限 16–235'],['full','完整 0–255']], s.colorRange || 'auto', 'setIosColorRange')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>启用 HDR（10bit）</div><div class="p-setting-sub">需主机显卡与设备屏幕同时支持</div></div>
            <input class="p-switch" type="checkbox" aria-label="启用 HDR" ${s.hdr ? 'checked' : ''} onchange="setPref('checkbox_enable_hdr', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>丢包时优先保画质</div><div class="p-setting-sub">弱网短时丢包时避免文字突然发糊</div></div>
            <input class="p-switch" type="checkbox" aria-label="丢包时优先保画质" ${s.holdLossQuality !== false ? 'checked' : ''} onchange="setPref('checkbox_hold_loss_quality', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>在计费网络上节省流量</div><div class="p-setting-sub">使用 4G/5G 蜂窝网络时限制自动码率上限</div></div>
            <input class="p-switch" type="checkbox" aria-label="在计费网络上节省流量" ${s.saveMeteredData ? 'checked' : ''} onchange="setPref('checkbox_save_metered_data', this.checked)">
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">性能信息浮层 (HUD)</div>
          <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin-top:8px;">
            ${[
              ['off', '关闭', '纯净画面', '<div style="height:26px;border-radius:6px;background:rgba(14,21,27,.85);border:1px solid rgba(255,255,255,.12);display:flex;align-items:center;justify-content:center;margin-bottom:6px;"><span style="width:18px;height:2px;border-radius:2px;background:rgba(184,203,217,.35);"></span></div>'],
              ['simple', '简洁', 'FPS · 延迟', '<div style="height:26px;border-radius:6px;background:rgba(14,21,27,.85);border:1px solid rgba(255,255,255,.12);padding:4px;margin-bottom:6px;"><span style="display:block;width:62%;height:5px;border-radius:3px;background:#8EC5D0;"></span></div>'],
              ['detailed', '详细 · REC', '全链路+日志', '<div style="height:26px;border-radius:6px;background:rgba(14,21,27,.85);border:1px solid rgba(255,255,255,.12);padding:4px;position:relative;margin-bottom:6px;"><span style="display:block;width:54%;height:3px;border-radius:2px;background:#4ADE80;margin-bottom:3px;"></span><span style="display:block;width:44%;height:2px;border-radius:2px;background:#8EC5D0;margin-bottom:2px;"></span><span style="display:block;width:36%;height:2px;border-radius:2px;background:#8EC5D0;"></span><span style="position:absolute;top:4px;right:4px;width:5px;height:5px;border-radius:50%;background:#F87171;"></span></div>'],
            ].map(([val, lbl, sub, preview]) => {
              const curHud = s.hudMode || (s.perfOverlay ? 'simple' : 'off');
              const active = curHud === val;
              return `<button type="button" onclick="setPref('list_hud_mode','${val}')" style="text-align:center;padding:8px 6px;border-radius:12px;border:1px solid ${active ? '#8EC5D0' : 'rgba(255,255,255,.12)'};background:${active ? 'rgba(142,197,208,.16)' : 'rgba(255,255,255,.04)'};color:inherit;cursor:pointer;">${preview}<div style="font-size:12px;font-weight:600;color:${active ? '#8EC5D0' : 'inherit'};">${lbl}</div><div style="font-size:10.5px;opacity:.7;margin-top:2px;">${sub}</div></button>`;
            }).join('')}
          </div>
          <div class="p-setting-sub" style="margin-top:8px;">${(s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'detailed' ? '● 展示编解码/渲染全耗时，并自动每秒写入诊断日志' : (s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'simple' ? '左上角显示 1 行核心帧率、延迟与码率' : '隐藏性能浮层，远端画面零遮挡'}</div>
          <div class="p-setting-row" style="margin-top:8px;">
            <div class="p-setting-copy"><div>禁用连接波动提示</div><div class="p-setting-sub">隐藏串流中弱网波动时的状态横幅</div></div>
            <input class="p-switch" type="checkbox" aria-label="禁用连接波动提示" ${s.disableWarnings ? 'checked' : ''} onchange="setPref('checkbox_disable_warnings', this.checked)">
          </div>
        </div>
      </div>`;
    return;
  }

  if (state.modal === 'ios_shortcuts') {
    const s = state.settings;
    const curMode = ['bottom_lifted', 'top_dock', 'off'].includes(s.bottomShortcutMode) ? s.bottomShortcutMode : (s.streamBottomBar === false ? 'off' : 'bottom_lifted');
    const pillRow = (items, current, onSelect) =>
      `<div class="p-flat-seg">${items.map(([val, lbl]) =>
        `<button type="button" class="p-flat-seg-btn${String(current) === String(val) ? ' is-active' : ''}" onclick="${onSelect}('${val}')">${lbl}</button>`
      ).join('')}</div>`;
    modal.innerHTML = `
      <div class="p-modal-head p-flat-settings-head">
        <button class="p-flat-back-btn" aria-label="返回设置" type="button" onclick="state.iosSettingsTab='input'; openModal('settings');">← <span>快捷键栏与外置键盘</span></button>
      </div>
      <div class="p-modal-body p-flat-settings-body">
        <div class="p-flat-card">
          <div class="p-flat-card-label">串流操作速览</div>
          <div class="p-setting-sub" style="line-height:1.6;">• 串流中轻点悬浮控制球可切换画质、呼出键盘或断开连接<br>• 点击远端输入框与锁屏密码框会自动弹出系统键盘<br>• iPad 外接键盘时，⌘ 键已自动映射为远端 Win 键</div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">悬浮快捷键栏位置 · 默认避让任务栏</div>
          ${pillRow([['bottom_lifted','底部抬升'],['top_dock','顶部吸附'],['off','关闭']], curMode, 'setIosShortcutMode')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>悬浮球自动半透明</div><div class="p-setting-sub">无操作 3 秒后自动淡出，减少画面遮挡</div></div>
            <input class="p-switch" type="checkbox" aria-label="悬浮球自动半透明" ${s.streamHandleAutoDim !== false ? 'checked' : ''} onchange="state.settings.streamHandleAutoDim=this.checked; setPref('checkbox_stream_handle_auto_dim', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>显示右侧悬浮按钮</div><div class="p-setting-sub">在串流画面右侧显示可自定义快捷按钮（含屏幕键盘）</div></div>
            <input class="p-switch" type="checkbox" aria-label="显示右侧悬浮按钮" ${s.rightDockVisible !== false ? 'checked' : ''} onchange="state.settings.rightDockVisible=this.checked; setPref('checkbox_right_dock_visible', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>隐藏左侧悬浮球</div><div class="p-setting-sub">隐藏左侧串流菜单悬浮球（仍可通过手势或右侧菜单打开）</div></div>
            <input class="p-switch" type="checkbox" aria-label="隐藏左侧悬浮球" ${s.leftHandleHidden ? 'checked' : ''} onchange="state.settings.leftHandleHidden=this.checked; setPref('checkbox_left_handle_hidden', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>点文本框自动弹键盘</div><div class="p-setting-sub">未连实体键盘时点击远程输入框弹出输入法</div></div>
            <input class="p-switch" type="checkbox" aria-label="点文本框自动弹键盘" ${s.autoTextKeyboard !== false ? 'checked' : ''} onchange="setPref('checkbox_auto_text_keyboard', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>外置键盘 Esc 发送到电脑</div><div class="p-setting-sub">外接键盘按 Esc 直接透传给远程主机</div></div>
            <input class="p-switch" type="checkbox" aria-label="外置键盘 Esc 发送到电脑" ${s.escPassthrough !== false ? 'checked' : ''} onchange="state.settings.escPassthrough=this.checked; setPref('checkbox_esc_passthrough', this.checked)">
          </div>
        </div>
      </div>`;
    return;
  }

  if (state.modal === 'ios_gamepad') {
    const s = state.settings;
    const curOsc = String(Number(s.onscreenControls || 0));
    const curHostPad = ['host', 'xbox', 'ps'].includes(s.hostGamepadMode) ? s.hostGamepadMode : 'host';
    const pillRow = (items, current, onSelect) =>
      `<div class="p-flat-seg">${items.map(([val, lbl]) =>
        `<button type="button" class="p-flat-seg-btn${String(current) === String(val) ? ' is-active' : ''}" onclick="${onSelect}('${val}')">${lbl}</button>`
      ).join('')}</div>`;
    modal.innerHTML = `
      <div class="p-modal-head p-flat-settings-head">
        <button class="p-flat-back-btn" aria-label="返回设置" type="button" onclick="state.iosSettingsTab='input'; openModal('settings');">← <span>手柄与虚拟按键</span></button>
      </div>
      <div class="p-modal-body p-flat-settings-body">
        <div class="p-flat-card">
          <div class="p-flat-card-label">屏幕虚拟手柄叠加</div>
          ${pillRow([['0','关闭'],['1','简化'],['2','完整']], curOsc === '3' ? '2' : curOsc, 'setIosOnscreenControls')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">主机模拟手柄型号</div>
          ${pillRow([['host','跟随主机'],['xbox','Xbox'],['ps','PlayStation']], curHostPad, 'setIosHostGamepadMode')}
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>自动检测多手柄</div><div class="p-setting-sub">支持多只蓝牙/MFi 手柄分别映射为 1P–4P</div></div>
            <input class="p-switch" type="checkbox" aria-label="自动检测多手柄" ${s.multiController !== false ? 'checked' : ''} onchange="setPref('checkbox_multi_controller', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>交换手柄 A/B 与 X/Y 键位</div><div class="p-setting-sub">适配 Nintendo Switch 或日系确认键布局</div></div>
            <input class="p-switch" type="checkbox" aria-label="交换手柄键位" ${s.swapGamepadFaceButtons ? 'checked' : ''} onchange="setPref('checkbox_swap_gamepad_face_buttons', this.checked)">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>右摇杆模拟鼠标视角</div><div class="p-setting-sub">虚拟手柄右摇杆滑动转换为 3D 鼠标视角移动</div></div>
            <input class="p-switch" type="checkbox" aria-label="右摇杆模拟鼠标视角" ${s.oscRightStickMouseLook ? 'checked' : ''} onchange="state.settings.oscRightStickMouseLook=this.checked; setPref('checkbox_osc_right_stick_mouse_look', this.checked)">
          </div>
        </div>
      </div>`;
    return;
  }

  if (state.modal === 'ios_self_check') {
    const s = state.settings;
    const maxFps = Number(s.maxFps || 120);
    const onlineCount = state.devices.filter(d => d.online).length;
    modal.innerHTML = `
      <div class="p-modal-head p-flat-settings-head">
        <button class="p-flat-back-btn" aria-label="返回" type="button" onclick="closeModal()">← <span>本机状态自查</span></button>
      </div>
      <div class="p-modal-body p-flat-settings-body">
        <div class="p-flat-card">
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>Metal / VideoToolbox 硬件解码</div><div class="p-setting-sub">支持 AV1 / HEVC (H.265) / H.264 低延迟硬解</div></div>
            <span class="p-ios-check-ok">就绪</span>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>屏幕刷新率能力</div><div class="p-setting-sub">${maxFps >= 120 ? '支持 ProMotion 120 FPS 高刷串流' : '当前屏幕最高 ' + maxFps + ' FPS'}</div></div>
            <span class="p-port-pill">${maxFps} Hz</span>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>本地网络权限 (Local Network)</div><div class="p-setting-sub">${onlineCount > 0 ? '已发现 ' + onlineCount + ' 台局域网在线电脑' : '如无法发现主机，请在系统设置中允许本地网络'}</div></div>
            <span class="p-ios-check-ok">${onlineCount > 0 ? '正常' : '待检测'}</span>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>后台画中画 (PiP) 通道</div><div class="p-setting-sub">${s.pictureInPicture !== false ? '切后台自动保持小窗串流' : '已在「连接」设置中关闭'}</div></div>
            <span class="p-ios-check-ok">${s.pictureInPicture !== false ? '就绪' : '已关闭'}</span>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>默认连接与发现端口</div><div class="p-setting-sub">与 Windows / macOS / Linux 被控端统一</div></div>
            <span class="p-port-pill">${s.defaultPort || 48989}</span>
          </div>
        </div>
        <div class="p-modal-group">
          <button class="p-list-item" type="button" onclick="startIOSDiscovery()">
            ${ico('radar', 19)}
            <span><strong>重新扫描局域网设备</strong><small>触发 Bonjour 局域网广播探测</small></span>
            ${ico('chevronRight', 17)}
          </button>
          <button class="p-list-item" type="button" onclick="closeModal(); if(native()) native().openLogs();">
            ${ico('terminal', 19)}
            <span><strong>查看与上传诊断日志</strong><small>生成脱敏诊断包排查连接与解码问题</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>
      </div>`;
    return;
  }

"""
    ios_submodals_block = """}
function setIosResolution(val) {
  if (val === '__custom__') {
    const row = document.getElementById('ios-custom-res-row');
    if (row) row.style.display = 'flex';
    return;
  }
  state.settings.resolution = val;
  setPref('list_resolution', val);
  renderModal();
}
function applyIosCustomResolution() {
  const wEl = document.getElementById('ios-custom-res-w');
  const hEl = document.getElementById('ios-custom-res-h');
  const err = document.getElementById('ios-custom-res-err');
  const w = Number((wEl && wEl.value || '').trim());
  const h = Number((hEl && hEl.value || '').trim());
  if (!Number.isInteger(w) || !Number.isInteger(h) || w < 320 || w > 8192 || h < 240 || h > 8192 || w % 2 !== 0 || h % 2 !== 0) {
    if (err) {
      err.textContent = '请输入偶数宽高（宽 320–8192，高 240–8192）';
      err.style.display = 'block';
    }
    return;
  }
  const value = w + 'x' + h;
  if (err) { err.style.display = 'none'; err.textContent = ''; }
  state.settings.resolution = value;
  setPref('list_resolution', value);
  renderModal();
}
function setIosFps(val) {
  if (val === '__custom__') {
    const row = document.getElementById('ios-custom-fps-row');
    if (row) row.style.display = 'flex';
    const inp = document.getElementById('ios-custom-fps-val');
    if (inp) { inp.focus(); inp.select(); }
    return;
  }
  state.settings.fps = val;
  setPref('list_fps', val);
  renderModal();
}
function applyIosCustomFps() {
  const inp = document.getElementById('ios-custom-fps-val');
  const err = document.getElementById('ios-custom-fps-err');
  const v = Number((inp?.value || '').trim());
  if (!Number.isInteger(v) || v < 24 || v > 240) {
    if (err) { err.textContent = '请输入 24–240 之间的整数帧率'; err.style.display = 'block'; }
    return;
  }
  if (err) { err.style.display = 'none'; err.textContent = ''; }
  state.settings.fps = String(v);
  setPref('list_fps', String(v));
  renderModal();
}
function setIosAutoBitrateMode(val) {
  state.settings.autoBitrateMode = val;
  setPref('list_auto_bitrate_mode', val);
  renderModal();
}
function setIosCodec(val) {
  state.settings.videoFormat = val;
  setPref('video_format', val);
  renderModal();
}
function setIosFramePacing(val) {
  const smooth = val === 'smooth';
  state.settings.framePacing = smooth;
  setPref('checkbox_frame_pacing', smooth);
  renderModal();
}
function setIosColorRange(val) {
  state.settings.colorRange = val;
  setPref('list_color_range', val);
  renderModal();
}
function setIosTouchMode(val) {
  const isTrackpad = val !== 'direct';
  state.settings.trackpad = isTrackpad;
  setPref('checkbox_touchscreen_trackpad', isTrackpad);
  renderModal();
}
function setIosTouchpadSpeed(val) {
  state.settings.touchpadSpeed = val;
  setPref('list_touchpad_pointer_speed', val);
  renderModal();
}
function setIosShortcutMode(val) {
  state.settings.bottomShortcutMode = val;
  state.settings.streamBottomBar = val !== 'off';
  setPref('bottom_shortcut_mode', val);
  renderModal();
}
function setIosOnscreenControls(val) {
  state.settings.onscreenControls = Number(val);
  setPref('list_onscreen_controls', val);
  renderModal();
}
function setIosHostGamepadMode(val) {
  state.settings.hostGamepadMode = val;
  setPref('host_gamepad_mode', val);
  renderModal();
}
function setIosAudioChannel(val) {
  state.settings.audioChannel = val;
  setPref('list_audio_channel', val);
  renderModal();
}
function setIosHostAudioMode(val) {
  const both = val === 'both';
  state.settings.hostAudio = both;
  setPref('checkbox_host_audio', both);
  renderModal();
}
function setIosHostMicBackend(val) {
  state.settings.hostMicBackend = val;
  setPref('host_microphone_backend', val);
  renderModal();
}

"""
    html = html[:settings_start] + ios_settings_block + about_block + ios_submodals_block + html[modal_end:]

    theme_start = html.index("function getMobileTheme()")
    theme_end = html.index("function applyThemeFlags()", theme_start)
    html = html[:theme_start] + (
        "function getMobileTheme() {\n"
        "  try {\n"
        "    const local = localStorage.getItem('piulink_theme');\n"
        "    if (['light', 'dark', 'system'].includes(local)) return local;\n"
        "  } catch (e) {}\n"
        "  const saved = state && state.settings && state.settings.theme;\n"
        "  if (['light', 'dark', 'system'].includes(saved)) return saved;\n"
        "  return 'light';\n"
        "}\n\n"
        "function setMobileTheme(val) {\n"
        "  const next = ['light', 'dark', 'system'].includes(val) ? val : 'dark';\n"
        "  state.settings.theme = next;\n"
        "  try { localStorage.setItem('piulink_theme', next); } catch (e) {}\n"
        "  applyThemeFlags();\n"
        "  setPref('matte_theme', next);\n"
        "}\n\n"
    ) + html[theme_end:]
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
  background: rgba(142, 197, 208, 0.16);
  color: var(--accent);
}
/* Master 5: Phone Portrait Home & 1-Page Flat Stream Settings */
#piulink-app .p-flat-settings-head {
  padding-bottom: 8px;
  border-bottom: 0;
}
#piulink-app .p-flat-back-btn {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 4px 2px;
  background: transparent;
  font-size: 17px;
  font-weight: 650;
  color: var(--ink);
}
#piulink-app .p-flat-tabs {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 2px 18px 10px;
}
#piulink-app .p-flat-tab {
  min-height: 30px;
  padding: 0 14px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 550;
  background: rgba(255, 255, 255, 0.08);
  border: 1px solid rgba(255, 255, 255, 0.12);
  color: var(--muted);
}
#piulink-app .p-flat-tab.is-active {
  background: #8EC5D0;
  color: #0F1C22;
  border-color: transparent;
  font-weight: 650;
}
#piulink-app .p-flat-settings-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 4px;
}
#piulink-app .p-flat-card {
  background: rgba(24, 32, 38, 0.74);
  -webkit-backdrop-filter: blur(32px);
  backdrop-filter: blur(32px);
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 16px;
  padding: 10px 14px;
}
#piulink-app[data-piu-theme="light"] .p-flat-card {
  background: rgba(255, 255, 255, 0.72);
  border-color: rgba(255, 255, 255, 0.65);
}
#piulink-app .p-flat-card-link {
  padding: 4px 6px;
}
#piulink-app .p-flat-card-label {
  font-size: 13px;
  font-weight: 550;
  color: var(--ink);
  margin-bottom: 8px;
}
#piulink-app .p-flat-seg {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
}
#piulink-app .p-flat-seg-btn {
  min-height: 34px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 550;
  background: rgba(255, 255, 255, 0.08);
  border: 1px solid rgba(255, 255, 255, 0.10);
  color: var(--muted);
}
#piulink-app .p-flat-seg-btn.is-active {
  background: #8EC5D0;
  color: #0F1C22;
  border-color: transparent;
  font-weight: 650;
}
#piulink-app .p-flat-slider-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 2px 0 4px;
}
#piulink-app .p-flat-slider-row .p-range {
  flex: 1;
  accent-color: #8EC5D0;
}
#piulink-app .p-flat-slider-val {
  flex: none;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}
#piulink-app .p-custom-res-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 10px;
}
#piulink-app .p-custom-res-input {
  width: 86px;
  min-height: 36px;
  padding: 6px 10px;
  border-radius: 9px;
  background: var(--soft, var(--piu-input-bg));
  color: var(--text, var(--ink));
  border: 1px solid var(--line);
  font-size: 13.5px;
  font-variant-numeric: tabular-nums;
}
#piulink-app .p-custom-res-sep {
  color: var(--sub, var(--muted));
  font-weight: 600;
}
#piulink-app .p-custom-res-apply {
  min-height: 36px;
  padding: 0 14px;
  font-size: 13px;
}
@media (max-width: 560px) {
  #piulink-app .p-hero {
    flex-direction: column;
    align-items: stretch;
    gap: 14px;
  }
  #piulink-app .p-hero-text {
    display: contents;
  }
  #piulink-app .p-device-art {
    order: 2;
    align-self: center;
    margin: 6px 0;
  }
  #piulink-app .p-connect-row {
    order: 3;
    width: 100%;
  }
  #piulink-app .p-connect-button {
    width: 100%;
    max-width: none;
    flex: 1;
  }
  #piulink-app .p-hero-sub,
  #piulink-app .p-progress {
    order: 4;
  }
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
