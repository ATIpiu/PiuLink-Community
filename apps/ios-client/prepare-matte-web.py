"""Copy the checked-out Android Matte page into the generated iOS Xcode app."""
import re
import subprocess
import sys
from pathlib import Path

CANONICAL = Path("piulink-android/app/src/main/assets/matte_ui/index.html")
RESOURCE = "PiuLinkMatte.html"


def apply_glass_preview(html: str) -> str:
    # Preserve the upstream home actions while showing one device on the home page.
    start = html.index("  const others = state.devices.filter")
    end = html.index("  root.innerHTML =", start)
    html = html[:start] + html[end:]
    html = html.replace('            <span class="p-route-tag">${esc(routeText)}</span>\n', "")
    connecting_status = "${isConn && state.connectingText ? " \
        "`<p class=\"p-hero-sub\" role=\"status\">${esc(state.connectingText)}</p>` : ''}"
    for subtitle in ('${heroSub ? `<p class="p-hero-sub">${esc(heroSub)}</p>` : \'\'}',
                     '<p class="p-hero-sub">${esc(heroSub)}</p>'):
        html = html.replace(subtitle, connecting_status)
    apps_start = html.find("            ${primary.online && primary.paired && !isConn")
    if apps_start >= 0:
        apps_end = html.index("            ${isConn", apps_start)
        html = html[:apps_start] + html[apps_end:]
    html = html.replace("        <p>点击右上角 + 或下方按钮，即可扫码、发现或直连电脑。</p>\n", "")
    html = html.replace("\n      ${communityStripHtml()}", "").replace("\n    ${othersHtml}\n    ${communityStripHtml()}", "")
    html = html.replace('              <span>新连接</span>\n', "")
    html = html.replace("<div class=\"p-device-art\" data-act=\"primary-action\" data-uuid=\"${esc(primary.uuid)}\">",
                        '<div class="p-device-art" aria-hidden="true">')
    topbar = '          <div class="p-topbar-actions">\n'
    html = html.replace(topbar, topbar + '''            <button class="p-top-new p-lan-discover" type="button" aria-label="局域网发现" onclick="startIOSDiscovery()">
              局域网
            </button>
''', 1)
    home_end = html.index("\n}\n\nfunction selectAndConnect")
    home_tail = html.rindex("    </div>`;", 0, home_end)
    html = html[:home_tail] + '''    </div>
    ${state.devices.length > 1 ? `
      <button class="p-list-item p-glass-other-devices" type="button" aria-label="设备列表" onclick="openModal('devices')">
        ${ico('monitor', 19)}<span><strong>其他设备</strong></span><span class="p-other-count">${state.devices.length - 1}</span>${ico('chevronRight', 17)}
      </button>` : ''}`;''' + html[home_tail + len("    </div>`;"):]

    devices_modal = """  if (state.modal === 'devices') {
    modal.innerHTML = `
      <div class="p-modal-head">
        <h2>其他设备</h2>
        <button class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()">${ico('x', 19)}</button>
      </div>
      <div class="p-modal-body">
        <div class="p-device-group">
          ${state.devices.filter(device => device.uuid !== state.selectedUuid).map(device => {
            const status = statusMeta(device);
            const name = device.remark || device.name || '未命名电脑';
            return `<div class="p-device-row">
              <button class="p-device-main" type="button" onclick="choosePreviewDevice(${iosMatteArg(device.uuid)})">
                ${ico('monitor', 18)}<span class="p-device-name">${esc(name)}</span>
                <span class="p-device-meta"><span class="p-dot ${status.dot}"></span>${esc(status.text)}</span>
              </button>
              <button class="p-icon-button" aria-label="设备操作" type="button" onclick="openDeviceActions(${iosMatteArg(device.uuid)})">
                ${ico('ellipsis', 18)}
              </button>
            </div>`;
          }).join('')}
        </div>
      </div>`;
    return;
  }

"""
    html = html.replace("  if (state.modal === 'new_conn') {", devices_modal + "  if (state.modal === 'new_conn') {", 1)
    html = html.replace("function selectAndConnect(uuid) {", """function choosePreviewDevice(uuid) {
  state.selectedUuid = uuid;
  if (native()) native().selectHost(uuid);
  closeModal();
  renderHome();
}

function selectAndConnect(uuid) {""")
    html = html.replace("if (state.modal === 'discovering') renderModal();",
                        "if (state.modal === 'discovering' || state.modal === 'devices') renderModal();")
    other_devices = """          ${state.devices.length > 1 ? `
          <button class="p-list-item" type="button" onclick="openModal('devices')">
            ${ico('monitor', 19)}<span><strong>其他设备</strong></span>${ico('chevronRight', 17)}
          </button>` : ''}
"""
    modal = html.index("  if (state.modal === 'device_actions'")
    first_group = html.index('        <div class="p-modal-group">\n', modal) + len('        <div class="p-modal-group">\n')
    html = html[:first_group] + other_devices + html[first_group:]
    for text in ("自动探测最优路线", "查看已发布应用或恢复正在运行的会话", "手动切换直连地址、Tailscale 或历史路线",
                 "发送局域网魔术包唤醒睡眠主机", "打开交互式远程命令终端", "通过加密通道高速发送本地文件",
                 "排查端口、配对状态或网络连通性", "结束当前远端挂起会话"):
        html = html.replace(f"<small>{text}</small>", "")
    html = html.replace("<small>${esc(cleanRoute(d.activeAddress) || '自动探测最优路线')}</small>", "")
    new_connection_start = html.index("  if (state.modal === 'new_conn') {")
    new_connection_end = html.index("  if (state.modal === 'discovering') {", new_connection_start)
    new_connection = html[new_connection_start:new_connection_end]
    new_connection = new_connection.replace('        <div class="p-divider-label">或</div>\n', "")
    new_connection = new_connection.replace("openModal('discovering'); if(native()) native().refreshDiscovery();", "startIOSDiscovery()")
    new_connection, count = re.subn(r"<small>[^<]*</small>", "", new_connection)
    if count != 5:
        raise ValueError("Unexpected New Connection action descriptions")
    for source, label in (("扫描二维码", "扫码"), ("发现附近的电脑", "发现附近电脑"),
                          ("连接历史与路线", "连接历史"), ("打开 Tailscale", "Tailscale"),
                          ("三步连接向导", "连接指南")):
        new_connection = new_connection.replace(f"<strong>{source}</strong>", f"<strong>{label}</strong>")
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
          return `<button class="p-list-item" type="button" onclick="choosePreviewDevice(${iosMatteArg(device.uuid)})">
            ${ico('monitor', 19)}<span><strong>${esc(device.remark || device.name || '未命名电脑')}</strong><small>${esc(status.text)}</small></span>${ico('chevronRight', 17)}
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
    for detail in ("关闭后使用更实的雾面底色", "减弱位移与缩放过渡"):
        html = html.replace(f"<small>{detail}</small>", "")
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

    # Update only the results so typing and late app responses keep the input focused.
    apps_start = html.index("  if (state.modal === 'apps') {")
    apps_end = html.index("  if (state.modal === 'settings') {", apps_start)
    apps = html[apps_start:apps_end]
    results_start = apps.index("        ${state.apps.loading")
    results_end = apps.index("\n      </div>\n      <div class=\"p-modal-foot\">", results_start)
    app_results = apps[results_start:results_end]
    helper = """function matteAppResults() {
  const q = state.apps.search.trim().toLowerCase();
  const list = state.apps.items.filter(a => !q || (a.name || '').toLowerCase().includes(q));
  return `
""" + app_results + """`;
}
function updateMatteAppResults() {
  const results = document.getElementById('matte-app-results');
  if (results) results.innerHTML = matteAppResults();
}
"""
    apps = apps[:results_start] + '        <div id="matte-app-results" aria-live="polite">${matteAppResults()}</div>' + apps[results_end:]
    apps = apps.replace("    const q = state.apps.search.trim().toLowerCase();\n", "")
    apps = apps.replace("    const list = state.apps.items.filter(a => !q || (a.name || '').toLowerCase().includes(q));\n", "")
    apps = apps.replace("state.apps.search=this.value; renderModal();", "state.apps.search=this.value; updateMatteAppResults();")
    html = html[:apps_start] + apps + html[apps_end:]
    html = html.replace("function renderModal() {", helper + "\nfunction renderModal() {")
    html = html.replace("if (state.modal === 'apps') renderModal();", "if (state.modal === 'apps') updateMatteAppResults();")

    html = html.replace("    const mbps = Math.max(1, Math.round(s.bitrateKbps / 1000));", """    const mbps = Math.max(1, Math.round(s.bitrateKbps / 1000));
    const resolutions = ['1280x720','1920x1080','2560x1440','3840x2160'];
    const frameRates = ['30','60','90','120'].filter(rate => Number(rate) <= (s.maxFps || 120));
    if (s.resolution && !resolutions.includes(s.resolution)) resolutions.unshift(s.resolution);
    if (s.fps && !frameRates.includes(s.fps)) frameRates.unshift(s.fps);""")
    html = html.replace("['1280x720','1920x1080','2560x1440','3840x2160'].map(v =>", "resolutions.map(v =>")
    html = html.replace("['30','60','90','120'].map(v =>", "frameRates.map(v =>")
    html = html.replace("function openAppsModal(uuid) {", """let matteAppsSequence = 0;
function openAppsModal(uuid) {
  const request = window.plBridgeInstance + '-' + ++matteAppsSequence;""")
    html = html.replace("search: '', uuid };", "search: '', uuid, request };")
    html = html.replace("native().loadApps(uuid);", "native().loadApps(uuid, request);")
    html = html.replace("if (res.uuid && res.uuid !== state.apps.uuid) return;",
        "if (res.uuid !== state.apps.uuid || res.request !== state.apps.request) return;")
    html = html.replace("function triggerScanQr() {\n  closeModal();", "function triggerScanQr() {")
    preview_style = """
#piulink-app .p-top-new { width: 40px; padding: 0; justify-content: center; }
#piulink-app .p-lan-discover { width: auto; min-height: 38px; padding: 0 9px; white-space: nowrap; }
#piulink-app .p-glass-other-devices { margin-top: 12px; border: 1px solid rgba(255, 255, 255, .64); background: rgba(255, 255, 255, .32); }
#piulink-app .p-other-count { flex: none; color: var(--muted); }
#piulink-app .p-hero h1 { margin-bottom: 0; }
#piulink-app .p-hero-sub { margin-block: 5px 0; }
#piulink-app .p-hero-text { min-width: 0; }
#piulink-app .p-device-art[aria-hidden="true"] { cursor: default; }
"""
    return html.replace("</style>", preview_style + "</style>", 1)



def add_matte_resource(repo: Path, checkout: Path) -> None:
    source = repo / CANONICAL
    if source.is_file():
        html = source.read_text(encoding="utf-8")
    else:
        # The Apple-only sparse checkout omits Android's file from the worktree.
        html = subprocess.check_output(
            ["git", "-C", str(repo), "show", f"HEAD:{CANONICAL.as_posix()}"]
        ).decode("utf-8")
    html = apply_glass_preview(html)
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
    if 'class="p-top-new" type="button"' in html:
        html = html.replace('class="p-top-new" type="button"', 'class="p-top-new" aria-label="新连接" type="button"')
    html = html.replace('class="p-icon-button" type="button" onclick="closeModal()"',
                        'class="p-icon-button" aria-label="关闭" type="button" onclick="closeModal()"')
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
    add_matte_resource(Path(__file__).resolve().parents[2], Path(sys.argv[1]).resolve())
