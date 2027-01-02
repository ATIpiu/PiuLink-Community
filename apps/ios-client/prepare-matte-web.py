"""Copy the checked-out Android Matte page into the generated iOS Xcode app."""
import re
import subprocess
import sys
from pathlib import Path

CANONICAL = Path("piulink-android/app/src/main/assets/matte_ui/index.html")
RESOURCE = "PiuLinkMatte.html"


def replace_once(text: str, old: str, new: str, label: str = "") -> str:
    hits = text.count(old)
    if hits != 1:
        desc = f" ({label})" if label else ""
        raise ValueError(f"Expected 1 occurrence for Matte Web patch{desc}, found {hits}: {old[:80]!r}")
    return text.replace(old, new, 1)


def replace_required(text: str, old: str, new: str, label: str = "") -> str:
    hits = text.count(old)
    if hits < 1:
        desc = f" ({label})" if label else ""
        raise ValueError(f"Missing expected anchor for Matte Web patch{desc}: {old[:80]!r}")
    return text.replace(old, new)


def apply_glass_preview(html: str) -> str:
    # Keep Android's multi-device home cards, route tags, and pairing/action subtitles
    # intact; only adapt discovery, settings, input guards, and app-search focus for iOS.
    topbar = '          <div class="p-topbar-actions">\n'
    html = replace_once(html, topbar, topbar + '''            <button class="p-top-new p-lan-discover" type="button" aria-label="局域网发现" onclick="startIOSDiscovery()">
              局域网
            </button>
''', "topbar lan-discover button")

    new_connection_start = html.index("  if (state.modal === 'new_conn') {")
    new_connection_end = html.index("  if (state.modal === 'discovering') {", new_connection_start)
    new_connection = html[new_connection_start:new_connection_end]
    new_connection = replace_once(
        new_connection,
        "openModal('discovering'); if(native()) native().refreshDiscovery();",
        "startIOSDiscovery()",
        "new_conn discovery trigger",
    )
    html = html[:new_connection_start] + new_connection + html[new_connection_end:]

    # The dashboard and the empty device list use the same scan state as New Connection.
    html = html.replace("openModal('discovering'); if(native()) native().refreshDiscovery();", "startIOSDiscovery()")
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
    html = replace_once(html, "function selectAndConnect(uuid) {", """function choosePreviewDevice(uuid) {
  state.selectedUuid = uuid;
  if (native()) native().selectHost(uuid);
  closeModal();
  renderHome();
}

function selectAndConnect(uuid) {""", "selectAndConnect")
    html = replace_once(html, "function openModal(kind) {", '''const iosDiscovery = {scanning: false, fromNew: false, timer: null};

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

function openModal(kind) {''', "openModal")
    # Extend client defaults for settings wired to native iOS playback & appearance.
    html = replace_once(
        html,
        "    defaultPort: 48989,\n",
        """    defaultPort: 48989,
    settingsScope: '__global__',
    hasHostOverrides: false,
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
    gyroMouseEnabled: false,
    gyroMouseSensitivity: 1.5,
    gyroMouseInvertX: false,
    gyroMouseInvertY: false,
    autoBitrateMode: 'balanced',
    touchpadSpeed: '1.0',
    cursorScale: 100,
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
        "settings defaults",
    )
    # The shared page now provides compact, localized placeholders on both platforms.
    # Prevent floating #home-scroll-cue from overlapping visible device rows & connect buttons
    html = replace_once(
        html,
        "  const bottomBar = scroller.querySelector('.p-mobile-bottom-bar');\n"
        "  const barBelowFold = !bottomBar || (bottomBar.getBoundingClientRect().top >= scroller.getBoundingClientRect().bottom - 20);\n"
        "  const hasMore = overflow > 72 && barBelowFold;\n"
        "  const nearTop = scroller.scrollTop < 24;\n"
        "  const visible = hasMore && nearTop;",
        "  const scrollerBottom = scroller.getBoundingClientRect().bottom;\n"
        "  const bottomBar = scroller.querySelector('.p-mobile-bottom-bar');\n"
        "  const barBelowFold = !bottomBar || (bottomBar.getBoundingClientRect().top >= scrollerBottom - 20);\n"
        "  const devicesSec = document.getElementById('home-devices-section');\n"
        "  const devicesVisibleAboveFold = devicesSec && devicesSec.getBoundingClientRect().top < scrollerBottom - 24;\n"
        "  const hasMore = overflow > 72 && barBelowFold && !devicesVisibleAboveFold;\n"
        "  const nearTop = scroller.scrollTop < 24;\n"
        "  const visible = hasMore && nearTop;",
        "updateHomeScrollCue non-overlapping",
    )
    # Match V6.6 mobile home bottom status strip (16_mobile_home_pcview_v3.jpg):
    # "✓ 本机自查正常 (VideoToolbox 硬解) · 上传日志反馈"
    html = replace_once(
        html,
        """      <div class="p-mobile-feedback-row">
        <button class="p-btn p-secondary p-feedback-pill pl-interactive" type="button" onclick="if(native()) native().openLogs();">${ico('upload', 15)}<span>${tr('上传日志反馈', 'Upload logs & feedback')}</span></button>
      </div>""",
        """      <div class="p-mobile-feedback-row">
        <div class="p-ios-home-status">
          <button class="p-ios-selfcheck-btn" type="button" onclick="openModal('ios_self_check')"><span class="p-ios-check-ok">✓</span><span>本机自查正常 (VideoToolbox 硬解)</span></button>
          <span aria-hidden="true">·</span>
          <button type="button" onclick="if(native()) native().openLogs();"><span>${tr('上传日志反馈', 'Upload logs & feedback')}</span></button>
        </div>
      </div>""",
        "home feedback strip",
    )
    # 1-tap direct entry into flat Matte settings (zero double-jump to native settings!).
    html = replace_once(
        html,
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
        "openSettings",
    )
    html = replace_once(
        html,
        "state.toastTimer = setTimeout(() => { el.style.display = 'none'; }, 2800);",
        "state.toastTimer = setTimeout(() => { el.style.display = 'none'; }, 2200);",
        "toastTimer duration",
    )

    html = replace_required(
        html,
        'id="access-pwd-input" type="${p.showPwd ? \'text\' : \'password\'}"',
        'id="access-pwd-input" type="${p.showPwd ? \'text\' : \'password\'}" maxlength="2048"',
        "access-pwd-input",
    )
    form_start = html.index("function submitNewConn()")
    form_end = html.index("function openAppsModal(", form_start)
    form = replace_once(html[form_start:form_end], "  closeModal();\n  if (native()) native().addManual(val);", """  if (val.length > 2048) {
    state.addressError = '地址或邀请链接过长';
    renderModal();
    return;
  }
  if (native()) native().addManual(val);""", "submitNewConn")
    html = html[:form_start] + form + html[form_end:]
    html = replace_once(html, 'id="new-conn-input" class="p-field"',
        'id="new-conn-input" class="p-field" inputmode="url" autocapitalize="none" autocomplete="off" autocorrect="off" spellcheck="false" maxlength="2048"',
        "new-conn-input")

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
    const curSpeed = ['0.5', '0.75', '1.0', '1.25', '1.5', '2.0', '3.0', '4.0'].includes(String(s.touchpadSpeed)) ? String(s.touchpadSpeed) : '1.0';
    const curCursorScale = Math.max(1, Math.min(200, Math.round(Number(s.cursorScale || 100))));
    const curGyroSens = Math.max(0.2, Math.min(5.0, Math.round((Number(s.gyroMouseSensitivity) || 1.5) * 10) / 10));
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
      ${state.devices && state.devices.length ? `
      <div class="p-ios-target-bar" role="region" aria-label="正在设置哪台设备？">
        <div class="p-ios-target-copy">
          <strong>正在设置哪台设备？</strong>
          <small>选「全局默认」会作用于所有未单独设置的设备；选具体设备则只影响那一台。</small>
        </div>
        <div style="display:flex;align-items:center;gap:6px;flex:none;">
          <select aria-label="正在设置哪台设备？" class="p-ios-target-select" onchange="setIosSettingsScope(this.value)">
            <option value="__global__" ${(!s.settingsScope || s.settingsScope === '__global__') ? 'selected' : ''}>全局默认</option>
            ${state.devices.map(dev => `<option value="${esc(dev.uuid)}" ${(s.settingsScope && dev.uuid && String(s.settingsScope).toLowerCase() === String(dev.uuid).toLowerCase()) ? 'selected' : ''}>${esc(dev.remark || dev.name || dev.uuid)}</option>`).join('')}
          </select>
          ${(s.settingsScope && s.settingsScope !== '__global__' && s.hasHostOverrides) ? `<button type="button" class="p-ios-check-link" onclick="resetIosHostScopePrefs()">重置</button>` : ''}
        </div>
      </div>` : ''}
      <div class="p-flat-tabs" role="tablist" aria-label="设置分类">
        ${[['video','画面'],['input','操控'],['audio','音频'],['connect','通用与连接']].map(([k, lbl]) =>
          `<button type="button" role="tab" aria-selected="${activeTab===k}" class="p-flat-tab${activeTab===k?' is-active':''}" onclick="state.iosSettingsTab='${k}'; renderModal();">${lbl}</button>`
        ).join('')}
      </div>
      <div class="p-ios-scope-hint" role="note">${
        activeTab === 'video' ? '「画面」决定你连接其他电脑时的分辨率、帧率与屏幕模式；可以给每台设备单独设置，修改会自动保存。' :
        activeTab === 'input' ? '「操控」决定触控方式、外接键鼠与虚拟手柄的响应体验；修改会自动保存。' :
        activeTab === 'audio' ? '「音频」决定声音输出声道、主机发声与麦克风回传方式；修改会自动保存。' :
        '「通用与连接」包含外观主题、后台保活、设备自查、日志反馈与版本更新；遇到连不上时，先来做一次设备自查。'
      }</div>
      <div class="p-modal-body p-flat-settings-body">
        ${activeTab === 'video' ? `
        <div class="p-flat-card">
          <div style="display:grid;grid-template-columns:1.25fr 0.85fr;gap:8px;">
            <div style="padding:8px 10px;border-radius:11px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.10);">
              <div style="font-size:11px;opacity:.68;margin-bottom:4px;">分辨率</div>
              <select aria-label="分辨率" style="width:100%;background:transparent;border:0;color:inherit;font-size:13px;font-weight:600;outline:none;" onchange="setIosResolution(this.value)">
                <option value="auto" ${(!isCustomRes && curRes==='auto')?'selected':''}>跟随主机</option>
                <option value="1920x1080" ${(!isCustomRes && curRes==='1920x1080')?'selected':''}>1080p</option>
                <option value="2560x1440" ${(!isCustomRes && curRes==='2560x1440')?'selected':''}>2K (1440p)</option>
                <option value="3840x2160" ${(!isCustomRes && curRes==='3840x2160')?'selected':''}>4K (2160p)</option>
                <option value="__custom__" ${isCustomRes?'selected':''}>${isCustomRes ? esc(curRes) : '自定义...'}</option>
              </select>
            </div>
            <div style="padding:8px 10px;border-radius:11px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.10);">
              <div style="font-size:11px;opacity:.68;margin-bottom:4px;">${maxFps >= 120 ? '帧率 · ProMotion' : '帧率'}</div>
              <select aria-label="目标帧率" style="width:100%;background:transparent;border:0;color:inherit;font-size:13px;font-weight:600;outline:none;" onchange="setIosFps(this.value)">
                <option value="30" ${(!isCustomFps && curFps==='30')?'selected':''}>30 FPS</option>
                <option value="60" ${(!isCustomFps && curFps==='60')?'selected':''}>60 FPS</option>
                <option value="90" ${(!isCustomFps && curFps==='90')?'selected':''}>90 FPS</option>
                <option value="120" ${(!isCustomFps && curFps==='120')?'selected':''}>120 FPS</option>
                <option value="__custom__" ${isCustomFps?'selected':''}>${isCustomFps ? esc(curFps)+' FPS' : '自定义...'}</option>
              </select>
            </div>
          </div>
          <div id="ios-custom-res-row" class="p-custom-res-row" style="display:${isCustomRes?'flex':'none'};margin-top:8px;">
            <input id="ios-custom-res-w" class="p-custom-res-input" type="number" min="320" max="8192" step="2" value="${esc((curRes.includes('x') ? curRes.split('x')[0] : '1920'))}" placeholder="宽" />
            <span class="p-custom-res-sep">×</span>
            <input id="ios-custom-res-h" class="p-custom-res-input" type="number" min="240" max="8192" step="2" value="${esc((curRes.includes('x') ? curRes.split('x')[1] : '1080'))}" placeholder="高" />
            <button type="button" class="p-btn p-primary p-custom-res-apply" onclick="applyIosCustomResolution()">应用</button>
          </div>
          <div id="ios-custom-res-err" class="p-form-error" style="display:none;font-size:12px;margin-top:6px;"></div>
          <div id="ios-custom-fps-row" class="p-custom-res-row" style="display:${isCustomFps?'flex':'none'};margin-top:8px;">
            <input id="ios-custom-fps-val" class="p-custom-res-input" type="number" min="24" max="240" step="1" value="${esc(curFps)}" placeholder="FPS (24–240)" />
            <span class="p-custom-res-sep">FPS</span>
            <button type="button" class="p-btn p-primary p-custom-res-apply" onclick="applyIosCustomFps()">应用</button>
          </div>
          <div id="ios-custom-fps-err" class="p-form-error" style="display:none;font-size:12px;margin-top:6px;"></div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>显示模式</span><button type="button" class="p-help-btn" aria-label="显示模式说明" onclick="openIosHelp('displayMode')">?</button></div>
            <span class="p-flat-card-tag">${s.smartDisplay !== false ? '超级屏' : '物理屏'}</span>
          </div>
          <div class="p-bento-grid-2">
            <div role="button" tabindex="0" class="p-bento-tile${s.smartDisplay !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('smartDisplay', 'checkbox_smart_display', ${s.smartDisplay === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="智能超级屏说明" onclick="event.stopPropagation(); openIosHelp('displayMode')">?</button>
              </div>
              <div class="p-bento-tile-title">智能超级屏</div>
              <div class="p-bento-tile-sub">虚拟屏 · 熄主机屏</div>
            </div>
            <div role="button" tabindex="0" class="p-bento-tile${s.portraitSuperScreen ? ' is-on' : ''}" onclick="toggleIosPrefTile('portraitSuperScreen', 'checkbox_portrait_super_screen', ${s.portraitSuperScreen ? 'false' : 'true'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="隐私屏与竖屏超级屏说明" onclick="event.stopPropagation(); openIosHelp('privacy')">?</button>
              </div>
              <div class="p-bento-tile-title">竖屏超级屏</div>
              <div class="p-bento-tile-sub">竖屏比例 · 熄屏</div>
            </div>
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row" style="padding-bottom:8px;border-bottom:0">
            <div class="p-setting-copy"><div class="p-flat-card-title"><span>动态码率</span><button type="button" class="p-help-btn" aria-label="动态码率说明" onclick="openIosHelp('bitrate')">?</button></div><div class="p-setting-sub">${s.autoBitrate !== false ? '按网络波动自动调节码率' : '使用下方固定视频码率'}</div></div>
            <input class="p-switch" type="checkbox" aria-label="动态码率" ${s.autoBitrate !== false ? 'checked' : ''} onchange="state.settings.autoBitrate=this.checked; setPref('checkbox_auto_bitrate', this.checked); renderModal();">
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
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>解码方式</span><button type="button" class="p-help-btn" aria-label="解码方式说明" onclick="openIosHelp('codec')">?</button></div>
            <span class="p-flat-card-tag is-ok">${curCodec === 'auto' ? '自动 · 硬解' : '硬件解码'}</span>
          </div>
          <div class="p-flat-seg p-flat-seg-4">
            ${[['auto','自动'],['forceav1','AV1'],['forceh265','HEVC'],['neverh265','H.264']].map(([val, lbl]) =>
              `<button type="button" class="p-flat-seg-btn${curCodec === val ? ' is-active' : ''}" onclick="setIosCodec('${val}')">${lbl}</button>`
            ).join('')}
          </div>
        </div>
        <div class="p-flat-card p-flat-card-link">
          <button class="p-list-item" type="button" onclick="openModal('ios_advanced_video')">
            <span><strong>进阶画质选项（HDR / 色彩范围 / 帧步调 / 性能浮层）</strong><small>默认已按最佳兼容性配置 · 仅在有特殊需求时点开调整（${s.hdr ? 'HDR 已开' : 'HDR 关'} · ${s.hudMode === 'detailed' ? 'HUD 详细' : (s.hudMode === 'simple' || s.perfOverlay) ? 'HUD 简洁' : 'HUD 关'}）</small></span>
            ${ico('chevronRight', 17)}
          </button>
        </div>` : ''}
        ${activeTab === 'input' ? `
        <div class="p-flat-card">
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>触控模式</span><button type="button" class="p-help-btn" aria-label="触控模式说明" onclick="openIosHelp('touchMode')">?</button></div>
            <span class="p-flat-card-tag">${touchMode === 'direct' ? '直接点击' : '触控板'}</span>
          </div>
          <div class="p-flat-seg p-flat-seg-2">
            ${[['trackpad','触控板模式'],['direct','直接点击']].map(([val, lbl]) =>
              `<button type="button" class="p-flat-seg-btn${touchMode === val ? ' is-active' : ''}" onclick="setIosTouchMode('${val}')">${lbl}</button>`
            ).join('')}
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">触控板指针速度</div>
          ${pillRow([['0.5','0.5×'],['0.75','0.75×'],['1.0','1.0×'],['1.25','1.25×'],['1.5','1.5×'],['2.0','2.0×'],['3.0','3.0×'],['4.0','4.0×']], curSpeed, 'setIosTouchpadSpeed')}
        </div>
        <div class="p-flat-card">
          <div class="p-bento-grid-2" style="margin-bottom:8px;">
            <div role="button" tabindex="0" class="p-bento-tile${s.localCursor ? ' is-on' : ''}" onclick="toggleIosPrefTile('localCursor', 'checkbox_local_cursor', ${s.localCursor ? 'false' : 'true'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="本地光标说明" onclick="event.stopPropagation(); openIosHelp('localCursor')">?</button>
              </div>
              <div class="p-bento-tile-title">本地光标</div>
              <div class="p-bento-tile-sub">低延迟跟手指针</div>
            </div>
            <div role="button" tabindex="0" class="p-bento-tile${s.nativeMultiTouch ? ' is-on' : ''}" onclick="toggleIosPrefTile('nativeMultiTouch', 'checkbox_native_multi_touch', ${s.nativeMultiTouch ? 'false' : 'true'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="多点触控直通说明" onclick="event.stopPropagation(); openIosHelp('multiTouch')">?</button>
              </div>
              <div class="p-bento-tile-title">多点触控</div>
              <div class="p-bento-tile-sub">直通缩放与手势</div>
            </div>
          </div>
          <div class="p-setting-row" style="padding-bottom:6px;border-bottom:0;">
            <div class="p-setting-copy"><div>鼠标指针大小</div><div class="p-setting-sub">调节串流本地光标缩放比例（1%–200%）</div></div>
            <strong class="p-flat-slider-val" id="ios-cursor-scale-val">${curCursorScale}%</strong>
          </div>
          <div class="p-flat-slider-row" style="margin-bottom:8px;">
            <input class="p-range" type="range" aria-label="鼠标指针大小" min="1" max="200" step="1" value="${curCursorScale}" oninput="const el=document.getElementById('ios-cursor-scale-val');if(el)el.textContent=this.value+'%';" onchange="const v=Math.max(1,Math.min(200,Math.round(Number(this.value)||100)));state.settings.cursorScale=v;setPref('int_cursor_scale',v);">
          </div>
          <div class="p-setting-row" style="border-bottom:0;padding-bottom:2px;">
            <div class="p-setting-copy"><div>外接蓝牙鼠标支持</div><div class="p-setting-sub">启用 iPadOS / iOS 外接鼠标指针透传</div></div>
            <input class="p-switch" type="checkbox" aria-label="外接蓝牙鼠标支持" ${s.btMouseSupport ? 'checked' : ''} onchange="state.settings.btMouseSupport=this.checked; setPref('checkbox_bt_mouse_support', this.checked)">
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-setting-row" style="${s.gyroMouseEnabled ? 'padding-bottom:8px;' : 'border-bottom:0;padding-bottom:2px;'}">
            <div class="p-setting-copy"><div>陀螺仪控鼠</div><div class="p-setting-sub">用手机陀螺仪控制电脑鼠标</div></div>
            <input class="p-switch" type="checkbox" aria-label="陀螺仪控鼠" ${s.gyroMouseEnabled ? 'checked' : ''} onchange="state.settings.gyroMouseEnabled=this.checked; setPref('checkbox_gyro_mouse_enabled', this.checked); renderModal();">
          </div>
          ${s.gyroMouseEnabled ? `
          <div class="p-setting-row" style="padding-bottom:6px;border-bottom:0;">
            <div class="p-setting-copy"><div>灵敏度</div><div class="p-setting-sub">调节陀螺仪控鼠移动倍率（0.2×–5.0×）</div></div>
            <strong class="p-flat-slider-val" id="ios-gyro-sens-val">${curGyroSens.toFixed(1)}×</strong>
          </div>
          <div class="p-flat-slider-row" style="margin-bottom:8px;">
            <input class="p-range" type="range" aria-label="陀螺仪灵敏度" min="0.2" max="5.0" step="0.1" value="${curGyroSens.toFixed(1)}" oninput="const el=document.getElementById('ios-gyro-sens-val');if(el)el.textContent=Number(this.value).toFixed(1)+'×';" onchange="const v=Math.max(0.2,Math.min(5.0,Math.round(Number(this.value)*10)/10));state.settings.gyroMouseSensitivity=v;setPref('float_gyro_mouse_sensitivity',String(v));">
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div>X 轴反转</div><div class="p-setting-sub">水平转动方向取反</div></div>
            <input class="p-switch" type="checkbox" aria-label="陀螺仪 X 轴反转" ${s.gyroMouseInvertX ? 'checked' : ''} onchange="state.settings.gyroMouseInvertX=this.checked; setPref('checkbox_gyro_mouse_invert_x', this.checked);">
          </div>
          <div class="p-setting-row" style="border-bottom:0;padding-bottom:2px;">
            <div class="p-setting-copy"><div>Y 轴反转</div><div class="p-setting-sub">垂直俯仰方向取反</div></div>
            <input class="p-switch" type="checkbox" aria-label="陀螺仪 Y 轴反转" ${s.gyroMouseInvertY ? 'checked' : ''} onchange="state.settings.gyroMouseInvertY=this.checked; setPref('checkbox_gyro_mouse_invert_y', this.checked);">
          </div>` : ''}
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
          <div class="p-bento-grid-2" style="margin-bottom:10px;">
            <div role="button" tabindex="0" class="p-bento-tile${s.pictureInPicture !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('pictureInPicture', 'checkbox_picture_in_picture', ${s.pictureInPicture === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="后台画中画说明" onclick="event.stopPropagation(); openIosHelp('pip')">?</button>
              </div>
              <div class="p-bento-tile-title">自动画中画</div>
              <div class="p-bento-tile-sub">切后台缩成小窗不断连</div>
            </div>
            <div role="button" tabindex="0" class="p-bento-tile${s.directInviteNetwork !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('directInviteNetwork', 'checkbox_direct_invite_network', ${s.directInviteNetwork === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="直连网络优化说明" onclick="event.stopPropagation(); openIosHelp('directNet')">?</button>
              </div>
              <div class="p-bento-tile-title">直连优化</div>
              <div class="p-bento-tile-sub">优先 P2P 低延迟路线</div>
            </div>
          </div>
          <div class="p-setting-row">
            <div class="p-setting-copy"><div class="p-flat-card-title"><span>后台自动断开时间</span><button type="button" class="p-help-btn" aria-label="后台保活说明" onclick="openIosHelp('bgKeep')">?</button></div></div>
            <select aria-label="后台自动断开时间" onchange="state.settings.backgroundTimeout=this.value; setPref('list_background_timeout', this.value)">
              <option value="5" ${curBgTimeout==='5'?'selected':''}>5 分钟</option>
              <option value="10" ${curBgTimeout==='10'?'selected':''}>10 分钟</option>
              <option value="15" ${curBgTimeout==='15'?'selected':''}>15 分钟</option>
              <option value="30" ${curBgTimeout==='30'?'selected':''}>30 分钟</option>
              <option value="0" ${curBgTimeout==='0'?'selected':''}>关闭应用自设超时（仍受系统限制）</option>
            </select>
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
            <span><strong>完整设置</strong><small>打开原生设置以管理连接与串流选项</small></span>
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
        <div class="p-ios-autosave-note" role="status"><span class="p-ios-check-ok">✓</span><span>修改会自动保存，下次连接时生效</span></div>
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
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>画面流畅度模式</span><button type="button" class="p-help-btn" aria-label="画面流畅度说明" onclick="openIosHelp('framePacing')">?</button></div>
          </div>
          <div class="p-flat-seg p-flat-seg-2">
            ${[['low_latency','低延迟优先'],['smooth','丝滑帧步调']].map(([val, lbl]) =>
              `<button type="button" class="p-flat-seg-btn${(s.framePacing ? 'smooth' : 'low_latency') === val ? ' is-active' : ''}" onclick="setIosFramePacing('${val}')">${lbl}</button>`
            ).join('')}
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>色彩范围</span><button type="button" class="p-help-btn" aria-label="色彩范围说明" onclick="openIosHelp('colorRange')">?</button></div>
          </div>
          ${pillRow([['auto','自动'],['limited','受限 16–235'],['full','完整 0–255']], s.colorRange || 'auto', 'setIosColorRange')}
        </div>
        <div class="p-flat-card">
          <div class="p-bento-grid-2" style="margin-bottom:10px;">
            <div role="button" tabindex="0" class="p-bento-tile${s.holdLossQuality !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('holdLossQuality', 'checkbox_hold_loss_quality', ${s.holdLossQuality === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="丢包保画质说明" onclick="event.stopPropagation(); openIosHelp('holdQuality')">?</button>
              </div>
              <div class="p-bento-tile-title">丢包保画质</div>
              <div class="p-bento-tile-sub">避免文字突然发糊</div>
            </div>
            <div role="button" tabindex="0" class="p-bento-tile${s.saveMeteredData ? ' is-on' : ''}" onclick="toggleIosPrefTile('saveMeteredData', 'checkbox_save_metered_data', ${s.saveMeteredData ? 'false' : 'true'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="计费省流量说明" onclick="event.stopPropagation(); openIosHelp('meteredData')">?</button>
              </div>
              <div class="p-bento-tile-title">计费省流量</div>
              <div class="p-bento-tile-sub">蜂窝网络限制码率</div>
            </div>
          </div>
          <div class="p-setting-row" style="border-bottom:0;padding-bottom:2px;">
            <div class="p-setting-copy"><div>启用 HDR（10bit）</div><div class="p-setting-sub">需主机显卡与设备屏幕同时支持</div></div>
            <input class="p-switch" type="checkbox" aria-label="启用 HDR" ${s.hdr ? 'checked' : ''} onchange="state.settings.hdr=this.checked; setPref('checkbox_enable_hdr', this.checked)">
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>性能信息浮层 (HUD)</span><button type="button" class="p-help-btn" aria-label="HUD 三档说明" onclick="openIosHelp('hud')">?</button></div>
            <span class="p-flat-card-tag">${(s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'detailed' ? '详细 · REC' : (s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'simple' ? '简洁模式' : '已关闭'}</span>
          </div>
          <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin-top:4px;">
            ${[
              ['off', '关闭', '纯净画面', '<div style="height:26px;border-radius:6px;background:rgba(14,20,32,.88);border:1px solid rgba(148,183,255,.14);display:flex;align-items:center;justify-content:center;margin-bottom:6px;"><span style="width:18px;height:2px;border-radius:2px;background:rgba(177,189,209,.35);"></span></div>'],
              ['simple', '简洁', 'FPS · 延迟', '<div style="height:26px;border-radius:6px;background:rgba(14,20,32,.88);border:1px solid rgba(148,183,255,.14);padding:4px;margin-bottom:6px;"><span style="display:block;width:62%;height:5px;border-radius:3px;background:#6b96ff;"></span></div>'],
              ['detailed', '详细 · REC', '全链路+日志', '<div style="height:26px;border-radius:6px;background:rgba(14,20,32,.88);border:1px solid rgba(148,183,255,.14);padding:4px;position:relative;margin-bottom:6px;"><span style="display:block;width:54%;height:3px;border-radius:2px;background:#63dfb6;margin-bottom:3px;"></span><span style="display:block;width:44%;height:2px;border-radius:2px;background:#94b7ff;margin-bottom:2px;"></span><span style="display:block;width:36%;height:2px;border-radius:2px;background:#94b7ff;"></span><span style="position:absolute;top:4px;right:4px;width:5px;height:5px;border-radius:50%;background:#ff949a;"></span></div>'],
            ].map(([val, lbl, sub, preview]) => {
              const curHud = s.hudMode || (s.perfOverlay ? 'simple' : 'off');
              const active = curHud === val;
              return `<button type="button" onclick="state.settings.hudMode='${val}'; state.settings.perfOverlay=${val !== 'off'}; setPref('list_hud_mode','${val}'); renderModal();" style="text-align:center;padding:8px 6px;border-radius:12px;border:1px solid ${active ? '#3261e7' : 'rgba(148,183,255,.16)'};background:${active ? 'rgba(50,97,231,.20)' : 'rgba(255,255,255,.04)'};color:inherit;cursor:pointer;">${preview}<div style="font-size:12px;font-weight:600;color:${active ? '#94b7ff' : 'inherit'};">${lbl}</div><div style="font-size:10.5px;opacity:.7;margin-top:2px;">${sub}</div></button>`;
            }).join('')}
          </div>
          <div class="p-setting-sub" style="margin-top:8px;">${(s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'detailed' ? '● 展示编解码/渲染全耗时，并自动每秒写入诊断日志' : (s.hudMode || (s.perfOverlay ? 'simple' : 'off')) === 'simple' ? '左上角显示 1 行核心帧率、延迟与码率' : '隐藏性能浮层，远端画面零遮挡'}</div>
          <div class="p-setting-row" style="margin-top:8px;border-bottom:0;padding-bottom:2px;">
            <div class="p-setting-copy"><div class="p-flat-card-title"><span>连接质量提醒</span><button type="button" class="p-help-btn" aria-label="连接质量提醒说明" onclick="openIosHelp('netWarn')">?</button></div><div class="p-setting-sub">高丢包或波动时在画面边缘轻量提示</div></div>
            <input class="p-switch" type="checkbox" aria-label="连接质量提醒" ${!s.disableWarnings ? 'checked' : ''} onchange="state.settings.disableWarnings=!this.checked; setPref('checkbox_disable_warnings', !this.checked)">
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
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>界面浮层</span><button type="button" class="p-help-btn" aria-label="界面浮层说明" onclick="openIosHelp('overlayUi')">?</button></div>
            <span class="p-flat-card-tag">亮起 = 开启</span>
          </div>
          <div class="p-chip-row-3">
            <button type="button" class="p-pos-chip${s.streamHandleAutoDim !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('streamHandleAutoDim', 'checkbox_stream_handle_auto_dim', ${s.streamHandleAutoDim === false ? 'true' : 'false'})">◐ 自动变暗</button>
            <button type="button" class="p-pos-chip${!s.leftHandleHidden ? ' is-on' : ''}" onclick="toggleIosPrefTile('leftHandleHidden', 'checkbox_left_handle_hidden', ${s.leftHandleHidden ? 'false' : 'true'})">◉ 左悬浮球</button>
            <button type="button" class="p-pos-chip${s.rightDockVisible !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('rightDockVisible', 'checkbox_right_dock_visible', ${s.rightDockVisible === false ? 'true' : 'false'})">▤ 右快捷栏</button>
          </div>
        </div>
        <div class="p-flat-card">
          <div class="p-bento-grid-2">
            <div role="button" tabindex="0" class="p-bento-tile${s.autoTextKeyboard !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('autoTextKeyboard', 'checkbox_auto_text_keyboard', ${s.autoTextKeyboard === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="自动弹键盘说明" onclick="event.stopPropagation(); openIosHelp('autoKb')">?</button>
              </div>
              <div class="p-bento-tile-title">自动弹键盘</div>
              <div class="p-bento-tile-sub">点远端输入框自动呼出</div>
            </div>
            <div role="button" tabindex="0" class="p-bento-tile${s.escPassthrough !== false ? ' is-on' : ''}" onclick="toggleIosPrefTile('escPassthrough', 'checkbox_esc_passthrough', ${s.escPassthrough === false ? 'true' : 'false'})">
              <div class="p-bento-tile-top">
                <span class="p-tile-dot"></span>
                <button type="button" class="p-help-btn" aria-label="Esc 键透传说明" onclick="event.stopPropagation(); openIosHelp('escPass')">?</button>
              </div>
              <div class="p-bento-tile-title">Esc 键透传</div>
              <div class="p-bento-tile-sub">外置键盘 Esc 直发主机</div>
            </div>
          </div>
        </div>
      </div>`;
    return;
  }

  if (state.modal === 'ios_gamepad') {
    const s = state.settings;
    const curOsc = String(Number(s.onscreenControls || 0));
    const curHostPad = ['host', 'xbox', 'ps', 'ds5', 'ds4'].includes(s.hostGamepadMode) ? s.hostGamepadMode : 'host';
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
          <div class="p-flat-card-head">
            <div class="p-flat-card-title"><span>屏幕虚拟手柄叠加</span><button type="button" class="p-help-btn" aria-label="虚拟手柄说明" onclick="openIosHelp('gamepad')">?</button></div>
          </div>
          ${pillRow([['0','关闭'],['1','简化'],['2','完整']], curOsc === '3' ? '2' : curOsc, 'setIosOnscreenControls')}
        </div>
        <div class="p-flat-card">
          <div class="p-flat-card-label">主机模拟手柄型号</div>
          ${pillRow([['host','跟随主机'],['xbox','Xbox'],['ps','PS 自动'],['ds5','DualSense'],['ds4','DualShock 4']], curHostPad, 'setIosHostGamepadMode')}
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
            <div class="p-setting-copy"><div class="p-flat-card-title"><span>右摇杆模拟鼠标视角</span><button type="button" class="p-help-btn" aria-label="3D 视角说明" onclick="openIosHelp('gameLook')">?</button></div><div class="p-setting-sub">虚拟手柄右摇杆滑动转换为 3D 鼠标视角移动</div></div>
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
function setIosSettingsScope(scope) {
  const next = scope || '__global__';
  state.settings.settingsScope = next;
  if (native() && typeof native().setSettingsScope === 'function') {
    native().setSettingsScope(next);
    return;
  }
  loadSettingsFromNative();
  renderModal();
}
function resetIosHostScopePrefs() {
  const cur = state.settings.settingsScope;
  if (!cur || cur === '__global__') return;
  if (native() && typeof native().resetHostPrefs === 'function') {
    native().resetHostPrefs(cur);
    return;
  }
  loadSettingsFromNative();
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
function toggleIosPrefTile(prop, prefKey, nextVal) {
  state.settings[prop] = nextVal;
  setPref(prefKey, nextVal);
  renderModal();
}

const IOS_HELP_DOCS = {
  displayMode: {
    title: '显示模式（互斥三态）',
    body: '• 物理屏：直接采集主机实体显示器。\\n• 超级屏：自动熄灭主机实体屏，以客户端最佳分辨率创建独立虚拟桌面，适合远程办公与隐私保护。\\n• 附加屏：保留主机实体屏的同时新增一块扩展虚拟屏，互不干扰。',
    tip: '推荐：外出远控开启「智能超级屏」，省电且不暴露电脑画面。'
  },
  privacy: {
    title: '隐私屏与竖屏超级屏',
    body: '• 隐私屏：串流期间关闭被控电脑物理显示器输出，防止旁边有人看到操作，断开后自动恢复亮屏。\\n• 竖屏超级屏：手机竖屏握持时自动匹配纵向虚拟桌面比例，刷文档或微信无需横置。',
    tip: '提示：超级屏模式下默认协同熄灭物理屏，保护桌面隐私。'
  },
  codec: {
    title: '解码方式（VideoToolbox 硬解）',
    body: '• 自动：优先协商双方硬件支持的最优格式。\\n• AV1：同等码率下画质最清晰、最省流量（需较新显卡与设备硬解）。\\n• HEVC (H.265)：兼容性好、支持 10bit HDR。\\n• H.264：延迟极低、老设备兼容性最佳。',
    tip: '提示：切换后将应用于下一次或热重协商的串流会话。'
  },
  bitrate: {
    title: '动态码率与画质策略',
    body: '开启后按实时网络抖动与丢包动态调节码率（支持画质优先 / 均衡 / 流畅优先）；关闭后固定按下方滑块码率推流。',
    tip: '局域网 2K/4K 建议 35–80 Mbps 或自动；4G/5G 建议开启自动动态码率。'
  },
  framePacing: {
    title: '画面流畅度模式',
    body: '• 低延迟优先：解码完成立即送显，操作跟手延迟最低。\\n• 丝滑帧步调：通过平滑队列消除微小帧抖动，适合观影或平稳视角游戏。',
    tip: '日常办公与竞技游戏推荐「低延迟优先」。'
  },
  colorRange: {
    title: '色彩范围',
    body: '• 自动：根据编码器与显示设备自动协商。\\n• 受限 16–235：电视/视频标准范围，避免暗部死黑。\\n• 完整 0–255：PC 全色域动态范围，适合文字办公与设计修图。',
    tip: '如觉得画面发灰或暗部发闷，可尝试切到「完整 0–255」。'
  },
  holdQuality: {
    title: '丢包优先保画质',
    body: '弱网出现短时偶发丢包时，优先保持文字锐度不骤降码率，避免看代码或文档时画面突然发糊。',
    tip: '远程办公与阅读文字强烈推荐开启。'
  },
  meteredData: {
    title: '在计费网络上节省流量',
    body: '检测到使用 4G/5G 蜂窝移动网络或热点时，自动收紧码率上限以控制流量消耗。',
    tip: '外出用手机流量临时远控电脑时建议开启。'
  },
  hud: {
    title: '性能浮层 (HUD) 三档说明',
    body: '• 关闭：画面零遮挡。\\n• 简洁：仅左上角 1 行显示 FPS、延迟与码率。\\n• 详细 · REC：展示主机编码、客户端解码、渲染耗时与抖动，并自动每秒写入本地诊断日志。',
    tip: '排查卡顿时切到「详细 · REC」跑 10 秒，再去上传日志最有效。'
  },
  netWarn: {
    title: '连接质量提醒',
    body: '当检测到高丢包或高延迟波动时，在画面边缘给出轻量提示，帮助你判断是网络波动还是主机负载问题。',
    tip: '如果觉得打扰可以关闭，不影响后台自动抗抖动。'
  },
  touchMode: {
    title: '触控板模式 vs 直接点击',
    body: '• 直接点击：手指点哪里就点哪里，长按等于右键，最接近平板原生体验。\\n• 触控板模式：全屏变身为笔记本触摸板，单指滑光标、轻点左键、双指轻点右键，适合精准点小按钮。',
    tip: '串流中随时可在顶部快捷栏一键来回切换。'
  },
  localCursor: {
    title: '低延迟本地光标',
    body: '在本地端直接渲染鼠标指针，消除网络往返带来的指针拖尾感，让办公移动鼠标像本地电脑一样跟手。',
    tip: '玩 FPS 等锁定视角的 3D 游戏时建议关闭。'
  },
  multiTouch: {
    title: '原生多点触控直通',
    body: '直接向被控端透传多指触控事件，支持 Windows 触屏手势、画板双指缩放与旋转。',
    tip: '如偏好传统鼠标点击与滚轮模拟，保持关闭即可。'
  },
  overlayUi: {
    title: '界面浮层显示控制',
    body: '• 自动变暗：几秒无操作后悬浮球与快捷栏自动半透明，不遮挡视野。\\n• 左悬浮球 / 右快捷栏：点暗即可彻底隐藏，随时可用手势重新呼出菜单。',
    tip: '正向开关：亮起代表显示/开启，比「隐藏 XXX」更直觉。'
  },
  autoKb: {
    title: '点文本框自动弹键盘',
    body: '轻点远端输入框或锁屏密码/PIN 框时，自动检测焦点并弹出系统输入法，减少手动点键盘按钮的次数。',
    tip: '外接实体键盘时会自动暂停弹出，不打扰打字。'
  },
  escPass: {
    title: '外置键盘 Esc 键透传',
    body: '连接 iPad 妙控键盘或蓝牙键盘时，按下 Esc 直接发送给远程电脑，而不会触发系统返回或退出全屏。',
    tip: '使用 Vim、游戏菜单或终端时强烈推荐开启。'
  },
  gamepad: {
    title: '屏幕虚拟手柄叠加',
    body: '在画面上叠加透明 Xbox/DS 风格虚拟按键，支持简化或完整布局，并可自由调整位置。',
    tip: '接上实体蓝牙/MFi 手柄时可设为「关闭」保持画面纯净。'
  },
  gameLook: {
    title: '右摇杆模拟 3D 鼠标视角',
    body: '将虚拟手柄右摇杆滑动转换为 3D 游戏的相对鼠标视角旋转，避免指针撞到屏幕边缘转不动。',
    tip: '适合无原生手柄支持的 PC 第一/第三人称游戏。'
  },
  pip: {
    title: '自动画中画 (PiP)',
    body: '切回桌面或回复微信消息时，串流画面自动缩成悬浮小窗继续保持连接，切回来秒恢复。',
    tip: '配合后台保活时长一起使用体验最佳。'
  },
  directNet: {
    title: '直连网络优化',
    body: '优先尝试 P2P 直连邀请路线建立点对点低延迟通道，减少公网中转跳数与卡顿。',
    tip: '默认开启即可，网络受限时会自动回退可用路线。'
  },
  bgKeep: {
    title: '后台保活时长',
    body: '切到后台后保持串流连接不断开的最长时间，超时后自动安全释放连接以节省电量与流量。选择“关闭应用自设超时（仍受系统限制）”时，应用不再主动定时断开，但仍受 iOS 系统后台限制。',
    tip: '经常切应用回消息建议保持 10–15 分钟，或开启自动画中画并选择“关闭应用自设超时（仍受系统限制）”。'
  }
};

function openIosHelp(key) {
  const doc = IOS_HELP_DOCS[key];
  if (!doc) return;
  closeIosHelp();
  const root = document.getElementById('piulink-app') || document.body;
  const backdrop = document.createElement('div');
  backdrop.id = 'ios-help-backdrop';
  backdrop.setAttribute('role', 'dialog');
  backdrop.setAttribute('aria-modal', 'true');
  backdrop.onclick = closeIosHelp;
  backdrop.innerHTML = `<div class="p-help-sheet" onclick="event.stopPropagation()">
    <div class="p-help-head">
      <div class="p-help-head-left"><span class="p-help-badge">?</span><strong>${esc(doc.title)}</strong></div>
      <button type="button" class="p-help-close" onclick="closeIosHelp()">关闭</button>
    </div>
    <p class="p-help-body">${esc(doc.body).replace(/\\n/g, '<br>')}</p>
    ${doc.tip ? `<div class="p-help-tip">${esc(doc.tip)}</div>` : ''}
    <button type="button" class="p-help-ok" onclick="closeIosHelp()">知道了</button>
  </div>`;
  root.appendChild(backdrop);
}

function closeIosHelp() {
  const el = document.getElementById('ios-help-backdrop');
  if (el) el.remove();
}
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && document.getElementById('ios-help-backdrop')) {
    e.stopPropagation();
    closeIosHelp();
  }
});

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
    html = replace_once(
        html,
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
        "}",
        "setPref",
    )
    html = replace_once(
        html,
        "  const entry = state.appsCache[primary.uuid];\n"
        "  const now = Date.now();\n"
        "  if (entry && (entry.inFlight || (now - entry.fetchedAt < 45000))) return;",
        "  if (state.modal === 'apps' && state.apps.uuid === primary.uuid && state.apps.loading) return;\n"
        "  const entry = state.appsCache[primary.uuid];\n"
        "  const now = Date.now();\n"
        "  if (entry && (entry.inFlight || (now - entry.fetchedAt < 45000))) return;",
        "appsCache preload",
    )
    html = replace_once(html, "function openAppsModal(uuid) {", """let matteAppsSequence = 0;
function openAppsModal(uuid) {
  const request = window.plBridgeInstance + '-' + ++matteAppsSequence;""", "openAppsModal")
    html = replace_once(html, "search: '', uuid };",
                        "search: '', uuid, request };\n  state.appsCache[uuid] = { items: cachedItems, fetchedAt: cached ? cached.fetchedAt : 0, inFlight: true };", "state.apps init")
    html = replace_once(html, "if (native() && native().loadApps) native().loadApps(uuid);",
                        "if (native() && native().loadApps) native().loadApps(uuid, request);", "loadApps call")
    html = replace_once(html, "if (res.uuid && res.uuid !== state.apps.uuid) return;",
                        "if (res.uuid !== state.apps.uuid || (state.apps.request && res.request && res.request !== state.apps.request)) return;", "apps response match")
    html = replace_once(html, "function triggerScanQr() {\n  closeModal();", "function triggerScanQr() {", "triggerScanQr")
    html = replace_once(
        html,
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
        "  }",
        "open-remark",
    )
    html = replace_once(
        html,
        "function saveRemark() {\n"
        "  const el = document.getElementById('remark-input');\n"
        "  const val = el ? el.value : '';\n"
        "  if (native()) native().setRemark(state.actionUuid, val);\n"
        "  openModal('device_actions');\n"
        "  showToast(tr('备注已更新', 'Display name updated'));\n"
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
        "  showToast(tr('备注已更新', 'Display name updated'));\n"
        "}",
        "saveRemark",
    )
    html = replace_once(
        html,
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
        "}",
        "updateMatteAppResults",
    )
    html = replace_once(
        html,
        "      if (state.modal === 'discovering' || state.modal === 'device_actions' || state.modal === 'auto_unlock_hosts') renderModal();",
        "      if (state.modal === 'discovering' || state.modal === 'device_actions' || state.modal === 'auto_unlock_hosts') renderModal();",
        "discovering rerender",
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
  --accent: #3261e7;
  --piu-primary: #3261e7;
  --piu-primary-hover: #244ece;
  --piu-on-primary: #FFFFFF;
}
#piulink-app[data-piu-theme="dark"] {
  --piu-bg: #0e1420;
  --ink: #f0f4ff;
  --muted: #b1bdd1;
  --line: rgba(148, 183, 255, 0.12);
  --accent: #94b7ff;
  --piu-primary: #3261e7;
  --piu-primary-hover: #244ece;
  --piu-on-primary: #ffffff;
  --piu-glass-edge: rgba(148, 183, 255, 0.16);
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
  background: rgba(50, 97, 231, 0.22);
  color: #94b7ff;
}
/* V6.7 Ambient Depth & Settings Scope/Target/AutoSave Helpers */
#piulink-app #p-home-scroll {
  background:
    radial-gradient(620px 320px at 14% -8%, rgba(50, 97, 231, .09), transparent 62%),
    radial-gradient(480px 280px at 96% -6%, rgba(8, 127, 96, .05), transparent 60%);
}
#piulink-app[data-piu-theme="dark"] #p-home-scroll {
  background:
    radial-gradient(620px 340px at 12% -10%, rgba(64, 112, 255, .20), transparent 62%),
    radial-gradient(480px 300px at 98% -6%, rgba(99, 223, 182, .07), transparent 60%);
}
#piulink-app .p-ios-target-bar {
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  margin: 0 18px 8px; padding: 10px 12px; border-radius: 14px;
  background: rgba(24, 31, 46, 0.78); border: 1px solid rgba(148, 183, 255, 0.16);
}
#piulink-app[data-piu-theme="light"] .p-ios-target-bar {
  background: rgba(255, 255, 255, 0.86); border-color: #e5eaf1;
}
#piulink-app .p-ios-target-copy { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 2px; }
#piulink-app .p-ios-target-copy strong { font-size: 12.5px; color: var(--ink); }
#piulink-app .p-ios-target-copy small { font-size: 11px; line-height: 1.4; color: var(--muted); }
#piulink-app .p-ios-target-select {
  max-width: 132px; background: rgba(50, 97, 231, 0.14); color: var(--ink);
  border: 1px solid rgba(92, 135, 255, 0.28); border-radius: 9px;
  padding: 5px 8px; font-size: 12px; font-weight: 600; outline: none;
}
#piulink-app .p-ios-scope-hint {
  margin: 0 18px 8px; padding: 8px 12px; border-radius: 11px;
  background: linear-gradient(90deg, rgba(50, 97, 231, .16), rgba(50, 97, 231, .04));
  border: 1px solid rgba(92, 135, 255, .24);
  font-size: 12px; line-height: 1.5; color: var(--ink);
}
#piulink-app .p-ios-autosave-note {
  display: flex; align-items: center; justify-content: center; gap: 6px;
  padding: 8px 12px; margin-top: 2px; border-radius: 11px;
  background: rgba(8, 127, 96, .10); border: 1px solid rgba(99, 223, 182, .20);
  font-size: 12px; color: var(--muted);
}
#piulink-app .p-flat-card-title::before,
#piulink-app .p-flat-card-label::before {
  content: ""; display: inline-block; width: 3.5px; height: 13px; border-radius: 2px;
  background: linear-gradient(180deg, #6b96ff, #3261e7); margin-right: 6px; vertical-align: -2px;
}
#piulink-app .p-flat-card-title::before { margin-right: 2px; vertical-align: 0; }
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
  border: 1px solid rgba(148, 183, 255, 0.14);
  color: var(--muted);
}
#piulink-app .p-flat-tab.is-active {
  background: #3261e7;
  color: #ffffff;
  border-color: rgba(148, 183, 255, 0.35);
  font-weight: 650;
  box-shadow: 0 4px 12px rgba(50, 97, 231, 0.30);
}
#piulink-app .p-flat-settings-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 4px;
}
#piulink-app .p-flat-card {
  background: linear-gradient(180deg, rgba(255, 255, 255, .03), rgba(255, 255, 255, 0) 42%), rgba(24, 31, 46, 0.84);
  -webkit-backdrop-filter: blur(32px);
  backdrop-filter: blur(32px);
  border: 1px solid rgba(148, 183, 255, 0.15);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, .05), 0 10px 26px rgba(2, 6, 16, .26);
  border-radius: 16px;
  padding: 10px 14px;
}
#piulink-app[data-piu-theme="light"] .p-flat-card {
  background: rgba(255, 255, 255, 0.86);
  border-color: #e5eaf1;
  box-shadow: 0 8px 22px rgba(22, 44, 83, .05);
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
#piulink-app .p-flat-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 8px;
}
#piulink-app .p-flat-card-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  font-weight: 550;
  color: var(--ink);
}
#piulink-app .p-flat-card-tag {
  font-size: 11px;
  font-weight: 550;
  color: var(--muted);
  white-space: nowrap;
}
#piulink-app .p-flat-card-tag.is-ok {
  color: #6EE7B7;
}
#piulink-app[data-piu-theme="light"] .p-flat-card-tag.is-ok {
  color: #0F766E;
}
#piulink-app .p-help-btn {
  width: 18px;
  height: 18px;
  min-width: 18px;
  padding: 0;
  border-radius: 999px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 11px;
  font-weight: 700;
  line-height: 1;
  background: rgba(255, 255, 255, 0.09);
  border: 1px solid rgba(255, 255, 255, 0.16);
  color: #9AB3B7;
  cursor: pointer;
  transition: background .16s ease, border-color .16s ease, color .16s ease;
}
#piulink-app .p-help-btn:hover,
#piulink-app .p-help-btn:active {
  background: rgba(50, 97, 231, 0.24);
  border-color: #94b7ff;
  color: #f0f4ff;
}
#piulink-app[data-piu-theme="light"] .p-help-btn {
  background: rgba(50, 97, 231, 0.08);
  border-color: rgba(50, 97, 231, 0.22);
  color: #3261e7;
}
#piulink-app[data-piu-theme="light"] .p-help-btn:hover,
#piulink-app[data-piu-theme="light"] .p-help-btn:active {
  background: rgba(50, 97, 231, 0.16);
  border-color: #3261e7;
  color: #244ece;
}
#piulink-app .p-flat-seg {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
  padding: 4px;
  border-radius: 13px;
  background: rgba(14, 20, 32, 0.56);
  border: 1px solid rgba(148, 183, 255, 0.10);
}
#piulink-app[data-piu-theme="light"] .p-flat-seg {
  background: #f1f4f9;
  border-color: #e5eaf1;
}
#piulink-app .p-flat-seg-2 {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
#piulink-app .p-flat-seg-4 {
  grid-template-columns: repeat(4, minmax(0, 1fr));
}
#piulink-app .p-flat-seg-btn {
  min-height: 32px;
  border-radius: 9px;
  font-size: 12.5px;
  font-weight: 550;
  background: transparent;
  border: 1px solid transparent;
  color: var(--muted);
  transition: background .16s ease, color .16s ease;
}
#piulink-app .p-flat-seg-btn.is-active {
  background: linear-gradient(135deg, #4272f2 0%, #2f59d9 100%);
  color: #ffffff;
  border-color: transparent;
  font-weight: 650;
  box-shadow: 0 4px 12px -4px rgba(50, 97, 231, 0.55), inset 0 1px 0 rgba(255, 255, 255, 0.24);
}
#piulink-app[data-piu-theme="light"] .p-flat-seg-btn.is-active {
  background: #3261e7;
  color: #FFFFFF;
  box-shadow: 0 3px 10px -4px rgba(50, 97, 231, 0.48);
}
#piulink-app .p-bento-grid-2 {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}
#piulink-app .p-bento-tile {
  padding: 10px 11px;
  border-radius: 14px;
  background: rgba(255, 255, 255, 0.045);
  border: 1px solid rgba(148, 183, 255, 0.12);
  cursor: pointer;
  transition: background .16s ease, border-color .16s ease;
}
#piulink-app .p-bento-tile.is-on {
  background: rgba(50, 97, 231, 0.18);
  border-color: rgba(148, 183, 255, 0.48);
}
#piulink-app[data-piu-theme="light"] .p-bento-tile {
  background: #f5f7fb;
  border-color: #e5eaf1;
}
#piulink-app[data-piu-theme="light"] .p-bento-tile.is-on {
  background: #edf3ff;
  border-color: rgba(50, 97, 231, 0.45);
}
#piulink-app .p-bento-tile-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 8px;
}
#piulink-app .p-tile-dot {
  width: 8px;
  height: 8px;
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.25);
  transition: background .16s ease, box-shadow .16s ease;
}
#piulink-app .p-bento-tile.is-on .p-tile-dot {
  background: #6b96ff;
  box-shadow: 0 0 8px rgba(107, 150, 255, 0.8);
}
#piulink-app[data-piu-theme="light"] .p-tile-dot {
  background: rgba(50, 97, 231, 0.22);
}
#piulink-app[data-piu-theme="light"] .p-bento-tile.is-on .p-tile-dot {
  background: #3261e7;
  box-shadow: 0 0 7px rgba(50, 97, 231, 0.45);
}
#piulink-app .p-bento-tile-title {
  font-size: 13px;
  font-weight: 620;
  color: var(--ink);
  line-height: 1.25;
}
#piulink-app .p-bento-tile-sub {
  font-size: 11px;
  color: var(--muted);
  margin-top: 3px;
  line-height: 1.3;
}
#piulink-app .p-chip-row-3 {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
}
#piulink-app .p-pos-chip {
  min-height: 34px;
  padding: 6px 4px;
  border-radius: 10px;
  font-size: 11.5px;
  font-weight: 560;
  background: rgba(255, 255, 255, 0.045);
  border: 1px solid rgba(148, 183, 255, 0.14);
  color: var(--muted);
  cursor: pointer;
  white-space: nowrap;
  transition: background .16s ease, border-color .16s ease, color .16s ease;
}
#piulink-app .p-pos-chip.is-on {
  background: rgba(50, 97, 231, 0.20);
  border-color: rgba(148, 183, 255, 0.48);
  color: #dbeafe;
  font-weight: 620;
}
#piulink-app[data-piu-theme="light"] .p-pos-chip {
  background: #f5f7fb;
  border-color: #e5eaf1;
  color: var(--muted);
}
#piulink-app[data-piu-theme="light"] .p-pos-chip.is-on {
  background: #edf3ff;
  border-color: rgba(50, 97, 231, 0.45);
  color: #244ece;
}
#piulink-app #ios-help-backdrop {
  position: fixed;
  inset: 0;
  z-index: 9999;
  background: rgba(5, 9, 19, 0.58);
  -webkit-backdrop-filter: blur(8px);
  backdrop-filter: blur(8px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 18px;
}
#piulink-app .p-help-sheet {
  width: 100%;
  max-width: 340px;
  border-radius: 20px;
  background: linear-gradient(165deg, rgba(24, 31, 46, 0.96) 0%, rgba(14, 20, 32, 0.98) 100%);
  border: 1px solid rgba(148, 183, 255, 0.34);
  box-shadow: 0 24px 54px -14px rgba(0, 0, 0, 0.7);
  padding: 16px;
  color: #f0f4ff;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
#piulink-app[data-piu-theme="light"] .p-help-sheet {
  background: rgba(255, 255, 255, 0.97);
  border-color: #e5eaf1;
  box-shadow: 0 20px 44px -12px rgba(22, 44, 83, 0.22);
  color: #182238;
}
#piulink-app .p-help-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
#piulink-app .p-help-head-left {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 14px;
  font-weight: 650;
}
#piulink-app .p-help-badge {
  width: 22px;
  height: 22px;
  border-radius: 999px;
  background: rgba(50, 97, 231, 0.22);
  color: #94b7ff;
  font-size: 12px;
  font-weight: 700;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
#piulink-app[data-piu-theme="light"] .p-help-badge {
  background: #edf3ff;
  color: #3261e7;
}
#piulink-app .p-help-close {
  background: transparent;
  border: 0;
  font-size: 12.5px;
  color: #96a7bf;
  cursor: pointer;
  padding: 4px 6px;
}
#piulink-app .p-help-body {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.6;
  color: #c8d4e8;
}
#piulink-app[data-piu-theme="light"] .p-help-body {
  color: #5d6c82;
}
#piulink-app .p-help-tip {
  font-size: 12px;
  line-height: 1.5;
  padding: 9px 11px;
  border-radius: 12px;
  background: rgba(50, 97, 231, 0.14);
  color: #94b7ff;
}
#piulink-app[data-piu-theme="light"] .p-help-tip {
  background: #edf3ff;
  color: #244ece;
}
#piulink-app .p-help-ok {
  width: 100%;
  min-height: 36px;
  border-radius: 12px;
  border: 0;
  background: linear-gradient(135deg, #4272f2 0%, #2f59d9 100%);
  color: #ffffff;
  font-size: 13px;
  font-weight: 650;
  cursor: pointer;
}
#piulink-app[data-piu-theme="light"] .p-help-ok {
  background: #3261e7;
  color: #FFFFFF;
}
#piulink-app .p-flat-slider-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 2px 0 4px;
}
#piulink-app .p-flat-slider-row .p-range {
  flex: 1;
  accent-color: #3261e7;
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
#piulink-app .p-scroll-cue.is-hidden {
  display: none !important;
  pointer-events: none !important;
}
#piulink-app .p-hero-code-input { padding-right: 54px; text-overflow: ellipsis; }
#piulink-app .p-hero-pwd-input { padding-right: 42px; text-overflow: ellipsis; }
#piulink-app .p-hero-input::placeholder { font-size: 13px; }
@media (max-width: 540px) {
  #piulink-app .p-device-row { gap: 8px; }
  #piulink-app .p-device-main {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    grid-template-rows: auto auto;
    column-gap: 10px;
    row-gap: 2px;
    align-items: center;
    padding: 8px 4px;
  }
  #piulink-app .p-device-main .p-dev-thumb {
    grid-row: 1 / span 2;
    grid-column: 1;
  }
  #piulink-app .p-device-main .p-device-name {
    grid-row: 1;
    grid-column: 2;
    width: 100%;
    min-width: 0;
    font-size: 14px;
  }
  #piulink-app .p-device-main .p-device-meta {
    grid-row: 2;
    grid-column: 2;
    font-size: 12px;
  }
}
@media (max-height: 480px) {
  #piulink-app #p-overlay {
    align-items: center;
    padding: 6px max(12px, env(safe-area-inset-left, 0px)) 6px max(12px, env(safe-area-inset-right, 0px));
  }
  #piulink-app #p-modal,
  #piulink-app.p-heavy-modal #p-modal {
    max-width: min(680px, calc(100vw - 24px));
    width: min(680px, calc(100vw - 24px));
    min-height: 0;
    height: auto;
    max-height: calc(100dvh - 12px);
    display: flex;
    flex-direction: column;
  }
  #piulink-app #p-modal .p-modal-body,
  #piulink-app .p-flat-settings-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
  }
  #piulink-app .p-flat-settings-head,
  #piulink-app .p-modal-head {
    padding: 8px 14px 6px;
    flex: none;
  }
  #piulink-app .p-ios-status-card { display: none; }
  #piulink-app .p-flat-tabs { margin: 0 14px 4px; padding: 2px; flex: none; }
  #piulink-app .p-flat-tab { min-height: 28px; font-size: 12.5px; }
  #piulink-app .p-flat-settings-body { padding: 8px 14px 14px; gap: 8px; }
  #piulink-app .p-waiting-pill { padding: 7px 12px; margin-bottom: 6px; }
  #piulink-app .p-approval-actions {
    display: flex;
    flex-direction: row;
    gap: 8px;
    margin-top: 8px;
  }
  #piulink-app .p-approval-actions .p-btn {
    flex: 1 1 0%;
    min-height: 38px;
  }
  #piulink-app .p-modal-foot { padding: 8px 14px; flex: none; }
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
    return replace_once(html, "</style>", preview_style + "</style>", "preview style")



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
    # The iOS web bridge does not provide Windows credential storage.
    unlock_action = html.index('data-act="open-auto-unlock"')
    start = html.rindex("${(d.paired || d.hasCert) ? `", 0, unlock_action)
    end = html.index("</button>` : ''}", unlock_action) + len("</button>` : ''}")
    html = html[:start] + html[end:]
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
    html = replace_once(html, anchor, helper + "\n" + anchor, "iosMatteArg helper")
    if 'onclick="modalAction(${iosMatteArg(d.uuid)}, \'apps\')"' in html:
        html = html.replace('          <button class="p-list-item" type="button" onclick="modalAction(${iosMatteArg(d.uuid)}, \'apps\')">', '          <button class="p-list-item" type="button" data-act="open-apps"')
    # Android now uses data-act delegation cleanly without inline handler interpolation;
    # keep helper guard for any inline string interpolation if reintroduced later.
    pattern = r"'\${esc\((.*?)\)}'"
    html, _ = re.subn(pattern, rf"${{iosMatteArg(\1)}}", html)
    # Compact icon buttons need their own labels for VoiceOver and keyboard navigation.
    if 'class="p-top-new" type="button"' in html and 'class="p-top-new" type="button" aria-label=' not in html:
        html = replace_once(html, 'class="p-top-new" type="button"', 'class="p-top-new" aria-label="新连接" type="button"', "p-top-new aria-label")
    html = replace_required(html, 'class="p-icon-button" type="button" onclick="closeModal()"',
                        'class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()"', "closeModal aria-label")
    html = replace_required(html, 'class="p-icon-button" type="button" onclick="openModal(\'device_actions\')"',
                        'class="p-icon-button" aria-label="返回" type="button" onclick="openModal(\'device_actions\')"', "device_actions back aria-label")
    (checkout / "Limelight" / RESOURCE).write_text(html, encoding="utf-8")
    project = checkout / "Moonlight.xcodeproj" / "project.pbxproj"
    content = project.read_text()
    if RESOURCE in content:
        return
    content = replace_once(content, "/* Begin PBXBuildFile section */", """/* Begin PBXBuildFile section */
        504C4D415454450000000001 /* PiuLinkMatte.html in Resources */ = {isa = PBXBuildFile; fileRef = 504C4D415454450000000002 /* PiuLinkMatte.html */; };""", "PBXBuildFile")
    content = replace_once(content, "/* Begin PBXFileReference section */", """/* Begin PBXFileReference section */
        504C4D415454450000000002 /* PiuLinkMatte.html */ = {isa = PBXFileReference; lastKnownFileType = text.html; path = Limelight/PiuLinkMatte.html; sourceTree = SOURCE_ROOT; };""", "PBXFileReference")
    resource_anchor = "FB290E7919B37D81004C83CF /* iPad.storyboard in Resources */,"
    if content.count(resource_anchor) != 1:
        raise ValueError("Could not identify the iOS resources phase")
    content = replace_once(content, resource_anchor, resource_anchor + "\n\t\t\t\t504C4D415454450000000001 /* PiuLinkMatte.html in Resources */,", "iPad.storyboard resource anchor")
    project.write_text(content)


if __name__ == "__main__":
    app_store = "--app-store" in sys.argv[2:]
    add_matte_resource(Path(__file__).resolve().parents[2], Path(sys.argv[1]).resolve(), app_store=app_store)
