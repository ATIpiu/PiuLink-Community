pub(super) fn render_script_wiring() -> String {
    format!(
        r#"
    // Modals & buttons wiring
    const btnDiscoverLan = document.getElementById('btn-discover-lan');
    const lanDiscoverPanel = document.getElementById('lan-discover-panel');
    const lanDiscoverList = document.getElementById('lan-discover-list');
    const btnCloseDiscover = document.getElementById('btn-close-discover');
    if (btnCloseDiscover && lanDiscoverPanel) {{
      btnCloseDiscover.addEventListener('click', () => {{
        lanDiscoverPanel.style.display = 'none';
      }});
    }}
    if (btnDiscoverLan && lanDiscoverPanel && lanDiscoverList) {{
      btnDiscoverLan.addEventListener('click', async () => {{
        if (btnDiscoverLan.disabled) return;
        const isZh = CURRENT_LANG.startsWith('zh');
        const origText = btnDiscoverLan.textContent;
        btnDiscoverLan.disabled = true;
        btnDiscoverLan.textContent = isZh ? '正在扫描…' : 'Scanning…';
        lanDiscoverPanel.style.display = 'block';
        lanDiscoverList.textContent = isZh
          ? '正在扫描局域网 PiuLink 主机 (mDNS + ARP + /24)…'
          : 'Scanning local network for PiuLink hosts…';
        try {{
          const res = await api('hosts/discover', {{ timeoutMs: 1600 }});
          const found = (res && res.hosts) || [];
          lanDiscoverList.innerHTML = '';
          if (!found.length) {{
            lanDiscoverList.innerHTML = `<div class="pl-muted" style="padding:8px 2px;">${{
              isZh
                ? '未发现局域网在线被控端（请确认对方已开启被控服务并与本机处于同一局域网，或直接使用 9 位远控码跨网连接）。'
                : 'No online LAN hosts discovered on this subnet.'
            }}</div>`;
          }} else {{
            found.forEach(item => {{
              const row = document.createElement('div');
              row.className = 'pl-row-between pl-list-row';
              const sub = `${{item.address}}:${{item.httpPort || 48989}}${{item.macAddress ? ' · ' + item.macAddress : ''}}`;
              row.innerHTML = `
                <div>
                  <strong>${{escapeHtml(item.name)}}</strong>
                  <div class="pl-muted" style="font-size:12px;">${{escapeHtml(sub)}}</div>
                </div>
                <button class="p-btn p-primary pl-mini-btn" type="button">${{
                  item.alreadySaved
                    ? (isZh ? '更新并连接' : 'Connect')
                    : (isZh ? '添加并连接' : 'Add & Connect')
                }}</button>
              `;
              row.querySelector('button').addEventListener('click', async () => {{
                try {{
                  const saved = await api('hosts/save', {{
                    uuid: item.uuid,
                    name: item.name,
                    address: item.address,
                    port: Number(item.httpPort) || 48989,
                    mac: item.macAddress || null
                  }});
                  await refreshHosts();
                  if (saved && saved.pairState === 'paired') {{
                    await openHostDetail(saved.uuid);
                  }} else if (saved && saved.uuid) {{
                    await runAuthorizeHost(saved.uuid);
                  }}
                }} catch (e) {{ toast(e.message, true); }}
              }});
              lanDiscoverList.appendChild(row);
            }});
            toast(isZh ? `已发现 ${{found.length}} 台局域网设备` : `Discovered ${{found.length}} LAN host(s)`);
          }}
        }} catch (e) {{
          lanDiscoverList.textContent = e.message || String(e);
          toast(e.message || String(e), true);
        }} finally {{
          btnDiscoverLan.disabled = false;
          btnDiscoverLan.textContent = origText;
        }}
      }});
    }}
    document.getElementById('btn-open-add-host').addEventListener('click', () => {{
      document.getElementById('modal-add-host').style.display = 'flex';
    }});
    const btnEmptyAddHost = document.getElementById('btn-empty-add-host');
    if (btnEmptyAddHost) {{
      btnEmptyAddHost.addEventListener('click', () => {{
        document.getElementById('modal-add-host').style.display = 'flex';
      }});
    }}
    const btnHeroPwdEye = document.getElementById('btn-hero-pwd-eye');
    if (btnHeroPwdEye) {{
      btnHeroPwdEye.addEventListener('click', () => {{
        const inp = document.getElementById('hero-remote-password');
        if (!inp) return;
        const show = inp.type === 'password';
        inp.type = show ? 'text' : 'password';
        btnHeroPwdEye.innerHTML = show ? ICON_EYE_OFF_SVG : ICON_EYE_SVG;
      }});
    }}
    const btnLhTempPwEye = document.getElementById('btn-lh-temp-pw-eye');
    if (btnLhTempPwEye) {{
      btnLhTempPwEye.addEventListener('click', () => {{
        const inp = document.getElementById('lh-temp-password');
        if (!inp) return;
        const show = inp.type === 'password';
        inp.type = show ? 'text' : 'password';
        btnLhTempPwEye.innerHTML = show ? ICON_EYE_OFF_SVG : ICON_EYE_SVG;
      }});
    }}
    const btnPrefAdvToggle = document.getElementById('btn-pref-advanced-toggle');
    const prefAdvBody = document.getElementById('pref-advanced-body');
    if (btnPrefAdvToggle && prefAdvBody) {{
      btnPrefAdvToggle.addEventListener('click', () => {{
        const expanded = btnPrefAdvToggle.getAttribute('aria-expanded') === 'true';
        btnPrefAdvToggle.setAttribute('aria-expanded', expanded ? 'false' : 'true');
        prefAdvBody.hidden = expanded;
      }});
    }}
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
    const SESSION_CTRL_STATE = new Map();
    const getSessionCtrlState = (sid) => {{
      if (!sid) return {{ mute: false, viewOnly: false }};
      let st = SESSION_CTRL_STATE.get(sid);
      if (!st) {{
        st = {{ mute: false, viewOnly: false }};
        SESSION_CTRL_STATE.set(sid, st);
      }}
      return st;
    }};
    const applySessionCtrlUi = (sid) => {{
      const st = getSessionCtrlState(sid);
      const muteBtn = document.getElementById('btn-ctrl-mute');
      const voBtn = document.getElementById('btn-ctrl-view-only');
      if (muteBtn) muteBtn.classList.toggle('p-primary', !!st.mute);
      if (voBtn) voBtn.classList.toggle('p-primary', !!st.viewOnly);
    }};
    const ctrlSel = document.getElementById('ctrl-session-select');
    if (ctrlSel) {{
      ctrlSel.addEventListener('change', () => {{
        const sid = activeControlSessionId();
        LAST_CTRL_SESSION_ID = sid;
        applySessionCtrlUi(sid);
        syncInStreamControlsFromSession(activeControlSession(), true);
      }});
    }}
    const ctrlBrSel = document.getElementById('ctrl-bitrate-select');
    if (ctrlBrSel) {{
      ctrlBrSel.addEventListener('change', () => {{
        const sid = activeControlSessionId();
        if (sid) {{
          CTRL_BITRATE_EDIT_GEN += 1;
          CTRL_BITRATE_DIRTY.set(sid, {{ gen: CTRL_BITRATE_EDIT_GEN, value: String(ctrlBrSel.value) }});
        }}
      }});
    }}
    document.getElementById('ctrl-privacy-screen').addEventListener('change', async (e) => {{
      const enabled = !!e.target.checked;
      const tile = e.target.closest('.v6-ctrl-tile');
      const targetSid = activeControlSessionId();
      const ok = await sendStreamControl(
        {{ command: 'setPrivacyScreen', enabled }},
        enabled
          ? (CURRENT_LANG.startsWith('zh') ? '已开启隐私屏' : 'Privacy screen enabled')
          : (CURRENT_LANG.startsWith('zh') ? '已关闭隐私屏' : 'Privacy screen disabled'),
        targetSid
      );
      if (!ok) {{
        e.target.checked = !enabled;
        if (tile) tile.classList.toggle('is-on', e.target.checked);
        return;
      }}
      if (tile) tile.classList.toggle('is-on', enabled);
      const sess = ACTIVE_SESSIONS.find(s => s.sessionId === targetSid);
      if (sess) sess.privacyScreen = enabled;
    }});
    document.getElementById('ctrl-lock-disconnect').addEventListener('change', async (e) => {{
      const enabled = !!e.target.checked;
      const targetSid = activeControlSessionId();
      const ok = await sendStreamControl(
        {{ command: 'setLockOnDisconnect', enabled }},
        enabled
          ? (CURRENT_LANG.startsWith('zh') ? '已启用断开后锁定主机' : 'Lock host on disconnect enabled')
          : (CURRENT_LANG.startsWith('zh') ? '已关闭断开后锁定主机' : 'Lock host on disconnect disabled'),
        targetSid
      );
      if (!ok) {{
        e.target.checked = !enabled;
        return;
      }}
      const sess = ACTIVE_SESSIONS.find(s => s.sessionId === targetSid);
      if (sess) sess.lockOnDisconnect = enabled;
    }});
    document.getElementById('btn-ctrl-bitrate').addEventListener('click', async () => {{
      const targetSid = activeControlSessionId();
      const kbps = Number(document.getElementById('ctrl-bitrate-select').value) || 20000;
      const submittedDraft = targetSid ? CTRL_BITRATE_DIRTY.get(targetSid) : null;
      const submittedGen = submittedDraft ? submittedDraft.gen : CTRL_BITRATE_EDIT_GEN;
      const reqGen = targetSid ? ((CTRL_BITRATE_REQ_GEN.get(targetSid) || 0) + 1) : 0;
      if (targetSid) CTRL_BITRATE_REQ_GEN.set(targetSid, reqGen);
      const ok = await sendStreamControl(
        {{ command: 'setBitrateKbps', value: kbps }},
        (CURRENT_LANG.startsWith('zh') ? '已调整码率至 ' : 'Bitrate set to ') + kbps + ' kbps',
        targetSid
      );
      if (ok && targetSid) {{
        const curDraft = CTRL_BITRATE_DIRTY.get(targetSid);
        if (curDraft && curDraft.gen === submittedGen) {{
          CTRL_BITRATE_DIRTY.delete(targetSid);
        }}
        if (reqGen >= (CTRL_BITRATE_APPLIED_GEN.get(targetSid) || 0)) {{
          CTRL_BITRATE_APPLIED_GEN.set(targetSid, reqGen);
          CTRL_SESSION_MUTATION_GEN += 1;
          CTRL_BITRATE_CONFIRMED.set(targetSid, {{ mutGen: CTRL_SESSION_MUTATION_GEN, bitrateKbps: kbps }});
          const sess = ACTIVE_SESSIONS.find(s => s.sessionId === targetSid);
          if (sess) {{
            sess.bitrateKbps = kbps;
            sess.hasBitrateOverride = true;
          }}
        }}
      }}
    }});
    document.getElementById('btn-ctrl-mute').addEventListener('click', async (e) => {{
      const btn = e.currentTarget;
      const targetSid = activeControlSessionId();
      const ok = await sendStreamControl(
        {{ command: 'toggleMute' }},
        CURRENT_LANG.startsWith('zh') ? '已切换静音状态' : 'Toggled mute',
        targetSid
      );
      if (ok && targetSid) {{
        const st = getSessionCtrlState(targetSid);
        st.mute = !st.mute;
        if (activeControlSessionId() === targetSid) {{
          btn.classList.toggle('p-primary', st.mute);
        }}
      }}
    }});
    document.getElementById('btn-ctrl-view-only').addEventListener('click', async (e) => {{
      const btn = e.currentTarget;
      const targetSid = activeControlSessionId();
      const ok = await sendStreamControl(
        {{ command: 'toggleViewOnly' }},
        CURRENT_LANG.startsWith('zh') ? '已切换仅观看模式' : 'Toggled view-only mode',
        targetSid
      );
      if (ok && targetSid) {{
        const st = getSessionCtrlState(targetSid);
        st.viewOnly = !st.viewOnly;
        if (activeControlSessionId() === targetSid) {{
          btn.classList.toggle('p-primary', st.viewOnly);
        }}
      }}
    }});
    document.getElementById('btn-ctrl-stats').addEventListener('click', () => {{
      sendStreamControl({{ command: 'toggleStats' }}, CURRENT_LANG.startsWith('zh') ? '已切换性能 HUD' : 'Toggled stats HUD');
    }});
    document.getElementById('btn-ctrl-fullscreen').addEventListener('click', () => {{
      sendStreamControl({{ command: 'toggleFullscreen' }}, CURRENT_LANG.startsWith('zh') ? '已切换全屏' : 'Toggled fullscreen');
    }});
    document.getElementById('btn-ctrl-files').addEventListener('click', async () => {{
      const sid = activeControlSessionId();
      const active = ACTIVE_SESSIONS.find(s => s.sessionId === sid) || ACTIVE_SESSIONS.find(s => s.running);
      switchTab('files');
      const sel = document.getElementById('file-target-host');
      if (sel && active && active.hostUuid && Array.from(sel.options).some(o => o.value === active.hostUuid)) {{
        sel.value = active.hostUuid;
      }}
      await loadRemoteRoots();
    }});
    document.getElementById('btn-ctrl-disconnect').addEventListener('click', async () => {{
      await sendStreamControl({{ command: 'stop' }}, CURRENT_LANG.startsWith('zh') ? '已断开串流' : 'Disconnected stream');
      await refreshSessions();
    }});
    document.querySelectorAll('[data-chord-cad]').forEach(btn => {{
      btn.addEventListener('click', () => {{
        sendStreamControl({{ command: 'sendCtrlAltDel' }}, 'Sent Ctrl+Alt+Del');
      }});
    }});
    document.querySelectorAll('[data-chord-vk]').forEach(btn => {{
      btn.addEventListener('click', () => {{
        const vk = Number(btn.getAttribute('data-chord-vk')) || 0;
        const modifiers = Number(btn.getAttribute('data-chord-mod')) || 0;
        sendStreamControl({{ command: 'sendKeyChord', vk, modifiers }}, 'Sent ' + btn.textContent.trim());
      }});
    }});
    document.getElementById('btn-sc-add').addEventListener('click', async () => {{
      const vkSel = document.getElementById('sc-key-vk');
      const vk = Number(vkSel.value) || 0;
      const keyName = vkSel.options[vkSel.selectedIndex]?.textContent || '';
      let modifiers = 0;
      const parts = [];
      if (document.getElementById('sc-mod-ctrl').checked) {{ modifiers |= 2; parts.push('Ctrl'); }}
      if (document.getElementById('sc-mod-alt').checked) {{ modifiers |= 4; parts.push('Alt'); }}
      if (document.getElementById('sc-mod-shift').checked) {{ modifiers |= 1; parts.push('Shift'); }}
      if (document.getElementById('sc-mod-win').checked) {{ modifiers |= 8; parts.push('Win'); }}
      parts.push(keyName);
      const labelInput = document.getElementById('sc-label');
      const submittedRawLabel = labelInput ? labelInput.value : '';
      const customLabel = submittedRawLabel.trim();
      const label = customLabel || parts.join('+');
      try {{
        await api('shortcuts', {{ action: 'add', label, vk, modifiers, keyName }});
        if (labelInput && labelInput.value === submittedRawLabel) {{
          labelInput.value = '';
        }}
        toast((CURRENT_LANG.startsWith('zh') ? '已保存自定义快捷键: ' : 'Saved custom shortcut: ') + label);
        await refreshCustomShortcuts();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-refresh').addEventListener('click', refreshLocalHost);
    document.getElementById('btn-lh-start').addEventListener('click', async () => {{
      try {{ await api('local-host/start', {{}}); toast('Local host started'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.querySelectorAll('[data-lh-mode]').forEach(b => b.addEventListener('click', async () => {{
      try {{ await api('local-host/mode', {{ mode: b.getAttribute('data-lh-mode') }}); toast('Mode updated'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }}));
    const btnVddCreate = document.getElementById('btn-lh-vdd-create');
    if (btnVddCreate) {{
      btnVddCreate.addEventListener('click', async () => {{
        const resSel = document.getElementById('lh-vdd-res');
        const resolution = resSel ? resSel.value : '1920x1080@60';
        btnVddCreate.disabled = true;
        try {{
          const r = await api('local-host/virtual-display', {{ action: 'create', resolution }});
          toast((r && r.message) || '虚拟屏已创建');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnVddCreate.disabled = false; }}
      }});
    }}
    const btnVddRemove = document.getElementById('btn-lh-vdd-remove');
    if (btnVddRemove) {{
      btnVddRemove.addEventListener('click', async () => {{
        btnVddRemove.disabled = true;
        try {{
          const r = await api('local-host/virtual-display', {{ action: 'remove' }});
          toast((r && r.message) || '虚拟屏已移除');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnVddRemove.disabled = false; }}
      }});
    }}
    async function copyCommandText(cmd, okMsg) {{
      const v = String(cmd || '').trim();
      if (!v) return;
      try {{
        await api('clipboard/write', {{ text: v }});
        toast(okMsg);
      }} catch (_e) {{
        try {{
          await navigator.clipboard.writeText(v);
          toast(okMsg);
        }} catch (_) {{ toast(v); }}
      }}
    }}
    for (const [btnId, msg] of [
      ['btn-lh-vdd-install-guide', '已复制 VKMS 虚拟屏驱动安装命令，请在终端执行'],
      ['btn-lh-vmic-guide', '已复制虚拟麦克风依赖安装命令，请在终端执行'],
      ['btn-lh-vspeaker-guide', '已复制虚拟扬声器命令，请在终端执行'],
      ['btn-lh-uinput-guide', '已复制 /dev/uinput 授权命令，请在终端执行后重新登录'],
    ]) {{
      const btn = document.getElementById(btnId);
      if (btn) {{
        btn.addEventListener('click', () => copyCommandText(btn.dataset.cmd, msg));
      }}
    }}
    async function copyInputValue(inputId, emptyMsg, okMsg) {{
      const inp = document.getElementById(inputId);
      const v = inp ? inp.value.trim() : '';
      if (!v) {{ toast(emptyMsg, true); return; }}
      try {{
        await api('clipboard/write', {{ text: v }});
        toast(okMsg);
      }} catch (_e) {{
        try {{
          if (navigator.clipboard && navigator.clipboard.writeText) {{
            await navigator.clipboard.writeText(v);
            toast(okMsg);
            return;
          }}
        }} catch (_e2) {{}}
        inp.focus();
        inp.select();
        const ok = document.execCommand && document.execCommand('copy');
        toast(ok ? okMsg : 'Clipboard copy unavailable', !ok);
      }}
    }}
    const btnRemoteCodeCopy = document.getElementById('btn-lh-remote-code-copy');
    if (btnRemoteCodeCopy) {{
      btnRemoteCodeCopy.addEventListener('click', () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        copyInputValue(
          'lh-remote-code',
          isZh ? '暂无远控码可复制' : 'No remote code to copy',
          isZh ? '已复制本机远控码' : 'Remote code copied'
        );
      }});
    }}
    async function copyPlainText(text, emptyMsg, okMsg) {{
      const v = String(text || '').trim();
      if (!v) {{ toast(emptyMsg, true); return; }}
      try {{
        await api('clipboard/write', {{ text: v }});
        toast(okMsg);
      }} catch (_e) {{
        try {{
          if (navigator.clipboard && navigator.clipboard.writeText) {{
            await navigator.clipboard.writeText(v);
            toast(okMsg);
            return;
          }}
        }} catch (_e2) {{}}
        toast(v);
      }}
    }}
    const btnHomeCodeCopy = document.getElementById('btn-home-lh-code-copy');
    if (btnHomeCodeCopy) {{
      btnHomeCodeCopy.addEventListener('click', () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const el = document.getElementById('home-lh-remote-code');
        const code = el ? el.textContent.replace(/[^\d\s]/g, '').trim() : '';
        copyPlainText(
          code,
          isZh ? '暂无远控码可复制' : 'No remote code to copy',
          isZh ? '已复制本机远控码' : 'Remote code copied'
        );
      }});
    }}
    const btnHomeTempPwEye = document.getElementById('btn-home-lh-temp-pw-eye');
    if (btnHomeTempPwEye) {{
      btnHomeTempPwEye.addEventListener('click', () => {{
        HOME_TEMP_PW_REVEALED = !HOME_TEMP_PW_REVEALED;
        renderHomeTempPassword();
      }});
    }}
    const btnHomeTempPwCopy = document.getElementById('btn-home-lh-temp-pw-copy');
    if (btnHomeTempPwCopy) {{
      btnHomeTempPwCopy.addEventListener('click', () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const disp = document.getElementById('home-lh-temp-pw-display');
        const raw = HOME_TEMP_PW_RAW || (disp && disp.dataset && disp.dataset.raw) || '';
        copyPlainText(
          raw,
          isZh ? '暂无临时密码可复制' : 'No temporary password to copy',
          isZh ? '已复制临时密码' : 'Temporary password copied'
        );
      }});
    }}
    const btnHomeTempPwRotate = document.getElementById('btn-home-lh-temp-pw-rotate');
    if (btnHomeTempPwRotate) {{
      btnHomeTempPwRotate.addEventListener('click', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        btnHomeTempPwRotate.disabled = true;
        try {{
          const res = await api('local-host/rotate-temp-password', {{}});
          if (res && res.tempPassword) {{
            HOME_TEMP_PW_RAW = res.tempPassword;
            renderHomeTempPassword();
          }}
          toast(isZh ? '临时密码已刷新' : 'Temporary password rotated');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnHomeTempPwRotate.disabled = false; }}
      }});
    }}
    const selHomeTempPwRot = document.getElementById('home-lh-temp-pw-rotation');
    if (selHomeTempPwRot) {{
      selHomeTempPwRot.addEventListener('change', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const mode = selHomeTempPwRot.value;
        try {{
          const payload = mode === 'customMinutes' ? {{ mode, minutes: 30 }} : {{ mode }};
          await api('local-host/set-temp-password-rotation', payload);
          toast(isZh ? '已更新临时密码切换策略' : 'Temporary password rotation policy updated');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
      }});
    }}
    const btnHomeGotoPw = document.getElementById('btn-home-lh-goto-pw');
    if (btnHomeGotoPw) {{
      btnHomeGotoPw.addEventListener('click', () => switchTab('local-host'));
    }}
    const btnHomeCenter = document.getElementById('btn-home-lh-center');
    if (btnHomeCenter) {{
      btnHomeCenter.addEventListener('click', () => switchTab('local-host'));
    }}
    const btnHomeInviteCopy = document.getElementById('btn-home-lh-invite-copy');
    if (btnHomeInviteCopy) {{
      btnHomeInviteCopy.addEventListener('click', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        if (HOME_INVITE_URL_RAW) {{
          await copyPlainText(
            HOME_INVITE_URL_RAW,
            isZh ? '暂无邀请链接可复制' : 'No invite link to copy',
            isZh ? '已复制邀请链接' : 'Invite link copied'
          );
          return;
        }}
        btnHomeInviteCopy.disabled = true;
        try {{
          await api('local-host/invite', {{ action: 'enable' }});
          await refreshLocalHost();
          if (HOME_INVITE_URL_RAW) {{
            await copyPlainText(
              HOME_INVITE_URL_RAW,
              isZh ? '暂无邀请链接可复制' : 'No invite link to copy',
              isZh ? '已生成并复制邀请链接' : 'Invite link generated and copied'
            );
          }} else {{
            toast(isZh ? '请先在「本机被控中心」设置固定密码后开启邀请' : 'Set an access password in Local Host Center first', true);
          }}
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnHomeInviteCopy.disabled = false; }}
      }});
    }}
    const heroCodeInp = document.getElementById('hero-remote-code');
    const heroPwdInp = document.getElementById('hero-remote-password');
    const heroConnectBtn = document.getElementById('btn-hero-connect-code');
    const heroHistBtn = document.getElementById('btn-hero-history-toggle');
    const heroHistDrop = document.getElementById('hero-history-dropdown');
    const openHistModalBtn = document.getElementById('btn-open-history');
    const histModal = document.getElementById('modal-history');
    const histModalList = document.getElementById('history-modal-list');
    const closeHistModalBtn = document.getElementById('btn-close-history-modal');
    const clearHistModalBtn = document.getElementById('btn-clear-history-modal');

    const LINUX_REMOTE_HIST_KEY = 'piulink_remote_code_history_v1';
    function loadLinuxRemoteHistory() {{
      try {{
        const raw = localStorage.getItem(LINUX_REMOTE_HIST_KEY);
        if (!raw) return [];
        const parsed = JSON.parse(raw);
        return Array.isArray(parsed) ? parsed.filter(i => i && typeof i.target === 'string' && i.target.trim() && !i.target.includes('/join#')).slice(0, 20) : [];
      }} catch (_) {{ return []; }}
    }}
    function saveLinuxRemoteHistory(list) {{
      try {{ localStorage.setItem(LINUX_REMOTE_HIST_KEY, JSON.stringify((list || []).slice(0, 20))); }} catch (_) {{}}
    }}
    function formatLinuxHistoryTarget(item) {{
      if (!item) return '';
      if (item.kind === 'remote_code') {{
        const d = String(item.target || '').replace(/\D/g, '');
        if (d.length === 9) return d.replace(/(\d{{3}})(?=\d)/g, '$1 ');
      }}
      return String(item.target || '');
    }}
    function linuxHistoryBadge(kind) {{
      if (kind === 'remote_code') return '9位远控码';
      if (kind === 'invite') return '邀请链接';
      return '直连地址';
    }}
    function linuxHistoryRelTime(ms) {{
      const t = Number(ms || 0);
      if (!t) return '';
      const diff = Math.max(0, Math.floor((Date.now() - t) / 1000));
      if (diff < 60) return '刚刚';
      if (diff < 3600) return Math.floor(diff / 60) + ' 分钟前';
      if (diff < 86400) return Math.floor(diff / 3600) + ' 小时前';
      return Math.floor(diff / 86400) + ' 天前';
    }}
    function recordLinuxRemoteHistory(raw, label) {{
      const trimmed = String(raw || '').trim();
      if (!trimmed || trimmed.includes("/join#")) return;
      const digits = trimmed.replace(/[\s-]+/g, '');
      const isCode = /^[1-9]\d{{8}}$/.test(digits);
      const target = isCode ? digits : trimmed;
      const kind = isCode ? 'remote_code' : ((trimmed.includes('/piulink/join#') || /^https?:\/\//i.test(trimmed)) ? 'invite' : 'direct');
      const cur = loadLinuxRemoteHistory();
      const key = target.toLowerCase();
      const prev = cur.find(i => String(i.target || '').toLowerCase() === key);
      const nextLabel = String(label || '').trim() || (prev && prev.label) || (isCode ? ('远程设备 ' + digits.replace(/(\d{{3}})(?=\d)/g, '$1 ')) : (kind === 'invite' ? 'PiuLink 邀请连接' : target));
      const next = [{{ target, kind, label: nextLabel, lastUsedMs: Date.now() }}, ...cur.filter(i => String(i.target || '').toLowerCase() !== key)];
      saveLinuxRemoteHistory(next);
      renderLinuxHistoryUI();
    }}
    function removeLinuxRemoteHistory(target) {{
      const key = String(target || '').trim().toLowerCase();
      saveLinuxRemoteHistory(loadLinuxRemoteHistory().filter(i => String(i.target || '').toLowerCase() !== key));
      renderLinuxHistoryUI();
    }}
    function clearLinuxRemoteHistory() {{
      saveLinuxRemoteHistory([]);
      renderLinuxHistoryUI();
    }}
    function closeHeroHistoryDrop() {{
      if (heroHistDrop) heroHistDrop.style.display = 'none';
      if (heroHistBtn) heroHistBtn.classList.remove('is-open');
    }}
    function renderLinuxHistoryUI() {{
      const list = loadLinuxRemoteHistory();
      if (heroHistDrop) {{
        heroHistDrop.innerHTML = '';
        if (!list.length) {{
          const empty = document.createElement('div');
          empty.className = 'v6-hero-history-empty';
          empty.textContent = '暂无 9 位远控码或连接历史';
          heroHistDrop.appendChild(empty);
        }} else {{
          list.slice(0, 10).forEach(item => {{
            const display = formatLinuxHistoryTarget(item);
            const row = document.createElement('div');
            row.className = 'v6-hero-history-row';
            const pickBtn = document.createElement('button');
            pickBtn.type = 'button';
            pickBtn.className = 'v6-hero-history-item';
            const rel = linuxHistoryRelTime(item.lastUsedMs);
            const sub = (item.label && item.label !== display && !String(item.label).endsWith(display))
              ? (rel ? item.label + ' · ' + rel : item.label)
              : rel;
            pickBtn.innerHTML = '<div class="v6-hero-history-main"><span class="v6-hero-history-code">' + escapeHtml(display) + '</span><span class="v6-hero-history-badge">' + escapeHtml(linuxHistoryBadge(item.kind)) + '</span></div>' + (sub ? '<span class="v6-hero-history-sub">' + escapeHtml(sub) + '</span>' : '');
            pickBtn.addEventListener('click', () => {{
              if (heroCodeInp) heroCodeInp.value = display;
              closeHeroHistoryDrop();
            }});
            const connBtn = document.createElement('button');
            connBtn.type = 'button';
            connBtn.className = 'v6-hero-history-act';
            connBtn.title = '立即连接';
            connBtn.textContent = '↗';
            connBtn.addEventListener('click', () => {{
              if (heroCodeInp) heroCodeInp.value = display;
              closeHeroHistoryDrop();
              connectByHeroRemoteCode();
            }});
            const delBtn = document.createElement('button');
            delBtn.type = 'button';
            delBtn.className = 'v6-hero-history-act is-del';
            delBtn.title = '移除此记录';
            delBtn.textContent = '×';
            delBtn.addEventListener('click', () => removeLinuxRemoteHistory(item.target));
            row.appendChild(pickBtn);
            row.appendChild(connBtn);
            row.appendChild(delBtn);
            heroHistDrop.appendChild(row);
          }});
        }}
        const foot = document.createElement('div');
        foot.className = 'v6-hero-history-foot';
        const allBtn = document.createElement('button');
        allBtn.type = 'button';
        allBtn.className = 'v6-hero-history-foot-btn';
        allBtn.textContent = '查看全部历史';
        allBtn.addEventListener('click', () => {{
          closeHeroHistoryDrop();
          if (histModal) histModal.style.display = 'flex';
          renderLinuxHistoryUI();
        }});
        foot.appendChild(allBtn);
        if (list.length) {{
          const clrBtn = document.createElement('button');
          clrBtn.type = 'button';
          clrBtn.className = 'v6-hero-history-foot-btn is-danger';
          clrBtn.textContent = '清空历史';
          clrBtn.addEventListener('click', clearLinuxRemoteHistory);
          foot.appendChild(clrBtn);
        }}
        heroHistDrop.appendChild(foot);
      }}
      if (histModalList) {{
        histModalList.innerHTML = '';
        if (!list.length) {{
          const empty = document.createElement('div');
          empty.className = 'pl-muted';
          empty.style.cssText = 'padding:22px 12px;text-align:center;';
          empty.textContent = '暂无历史连接记录。通过 9 位远控码、邀请链接或直连地址连接后会自动保存在这里。';
          histModalList.appendChild(empty);
        }} else {{
          list.forEach(item => {{
            const display = formatLinuxHistoryTarget(item);
            const rel = linuxHistoryRelTime(item.lastUsedMs);
            const row = document.createElement('div');
            row.className = 'pl-display-pill';
            const left = document.createElement('div');
            left.style.cssText = 'min-width:0;flex:1;';
            left.innerHTML = '<div style="font-weight:620;font-family:Consolas,monospace;">' + escapeHtml(display) + ' <span class="pl-badge" style="margin-left:6px;">' + escapeHtml(linuxHistoryBadge(item.kind)) + '</span></div>' +
              '<div class="pl-muted" style="font-size:12px;">' + escapeHtml((item.label || display) + (rel ? (' · ' + rel) : '')) + '</div>';
            const acts = document.createElement('div');
            acts.className = 'pl-actions';
            const goBtn = document.createElement('button');
            goBtn.type = 'button';
            goBtn.className = 'p-btn p-primary pl-mini-btn';
            goBtn.textContent = '连接';
            goBtn.addEventListener('click', () => {{
              if (heroCodeInp) heroCodeInp.value = display;
              if (histModal) histModal.style.display = 'none';
              connectByHeroRemoteCode();
            }});
            const rmBtn = document.createElement('button');
            rmBtn.type = 'button';
            rmBtn.className = 'p-btn pl-mini-btn';
            rmBtn.textContent = '删除';
            rmBtn.addEventListener('click', () => removeLinuxRemoteHistory(item.target));
            acts.appendChild(goBtn);
            acts.appendChild(rmBtn);
            row.appendChild(left);
            row.appendChild(acts);
            histModalList.appendChild(row);
          }});
        }}
      }}
    }}
    if (heroHistBtn && heroHistDrop) {{
      heroHistBtn.addEventListener('click', (ev) => {{
        ev.stopPropagation();
        const isOpen = heroHistDrop.style.display === 'block';
        if (isOpen) {{
          closeHeroHistoryDrop();
        }} else {{
          renderLinuxHistoryUI();
          heroHistDrop.style.display = 'block';
          heroHistBtn.classList.add('is-open');
        }}
      }});
      document.addEventListener('click', (ev) => {{
        if (!heroHistDrop.contains(ev.target) && ev.target !== heroHistBtn) {{
          closeHeroHistoryDrop();
        }}
      }});
    }}
    if (openHistModalBtn && histModal) {{
      openHistModalBtn.addEventListener('click', () => {{
        closeHeroHistoryDrop();
        renderLinuxHistoryUI();
        histModal.style.display = 'flex';
      }});
    }}
    if (closeHistModalBtn && histModal) {{
      closeHistModalBtn.addEventListener('click', () => {{ histModal.style.display = 'none'; }});
    }}
    if (clearHistModalBtn) {{
      clearHistModalBtn.addEventListener('click', clearLinuxRemoteHistory);
    }}
    renderLinuxHistoryUI();
    if (heroCodeInp) {{
      heroCodeInp.addEventListener('input', () => {{
        const raw = heroCodeInp.value;
        const digits = raw.replace(/\D/g, '');
        if (/^[\d\s-]+$/.test(raw) && digits.length > 0 && digits.length <= 9) {{
          heroCodeInp.value = digits.replace(/(\d{{3}})(?=\d)/g, '$1 ');
        }}
      }});
    }}
    async function connectByHeroRemoteCode() {{
      if (!heroCodeInp || !heroConnectBtn || heroConnectBtn.disabled) return;
      const code = heroCodeInp.value.trim();
      const pw = heroPwdInp ? heroPwdInp.value.trim() : '';
      if (!code) {{
        toast('请输入对方 9 位远控码、邀请链接或局域网 IP', true);
        return;
      }}
      closeHeroHistoryDrop();
      recordLinuxRemoteHistory(code, '');
      heroConnectBtn.disabled = true;
      heroConnectBtn.textContent = '正在连接…';
      try {{
        const added = await api('hosts/save', {{ address: code, name: '' }});
        const hostRec = (added && added.host) || added;
        const uuid = hostRec && (hostRec.uuid || (added && added.uuid) || hostRec.id);
        if (!uuid) throw new Error('未能解析目标主机 UUID');
        const digitsOnly = code.replace(/[\s-]+/g, '');
        const isRemoteCodeOrInvite = /^[1-9]\d{{8}}$/.test(digitsOnly) || code.includes('/join#');
        if (isRemoteCodeOrInvite && added && added.routeMode === 'p2p') {{
          heroConnectBtn.textContent = '正在建立 P2P 隧道…';
          await api('hosts/p2p-open', {{ uuid }});
        }}
        heroConnectBtn.textContent = '正在验证授权…';
        const heroRemEl = document.getElementById('hero-remember-password');
        const rememberPassword = !!(heroRemEl && heroRemEl.checked);
        if (pw) {{
          const authRes = await api('hosts/authorize', {{
            uuid,
            password: pw,
            rememberPassword,
            requestApproval: false
          }});
          if (authRes && !authRes.readyForAppList && authRes.status !== 'Authorized' && authRes.status !== 'AlreadyAuthorized') {{
            throw new Error(authRes.message || ('授权失败：' + (authRes.status || '未知状态')));
          }}
        }} else if (!hostRec || hostRec.pairState !== 'paired') {{
          const authRes = await api('hosts/authorize', {{
            uuid,
            requestApproval: true
          }});
          if (authRes && !authRes.readyForAppList && authRes.status !== 'Authorized' && authRes.status !== 'AlreadyAuthorized') {{
            throw new Error(authRes.message || ('授权未完成：' + (authRes.status || '已拒绝')));
          }}
        }}
        let desktopApp = {{ id: 0, title: 'Desktop' }};
        try {{
          const appsResp = await api('hosts/apps', {{ uuid }});
          const appItems = (appsResp && appsResp.apps) || [];
          const matched = appItems.find(a => /^(desktop|桌面)$/i.test(String((a && a.title) || '').trim()));
          if (matched) desktopApp = matched;
          else if (appItems.length > 0) desktopApp = appItems[0];
        }} catch (appErr) {{
          const errMsg = String((appErr && appErr.message) || appErr || '');
          const isAuthOrProtocolErr = /(401|403|unauthor|forbid|not\s+paired|pair|cert|tls|handshake|protocol|invalid\s+response|token|password|密码|未授权|未配对|证书|协议|拒绝)/i.test(errMsg);
          if (isAuthOrProtocolErr) {{
            throw new Error(errMsg ? ('获取远程应用列表失败（授权或协议异常）：' + errMsg) : '获取远程应用列表失败：授权或协议异常');
          }}
          if (typeof console !== 'undefined' && console.warn) {{
            console.warn('[PiuLink] hosts/apps failed, falling back to default Desktop:', errMsg);
          }}
        }}
        const screen = typeof currentClientScreenSize === 'function'
          ? currentClientScreenSize()
          : {{ width: 1920, height: 1080 }};
        await api('stream/launch', {{
          uuid,
          appId: Number(desktopApp.id) || 0,
          appTitle: desktopApp.title || 'Desktop',
          clientWidth: screen.width,
          clientHeight: screen.height
        }});
        toast('已启动桌面串流');
        heroCodeInp.value = '';
        if (heroPwdInp) heroPwdInp.value = '';
        if (typeof refreshHosts === 'function') await refreshHosts();
      }} catch (e) {{
        toast(e.message || String(e), true);
      }} finally {{
        heroConnectBtn.disabled = false;
        heroConnectBtn.textContent = '连接桌面 ↗';
      }}
    }}
    if (heroConnectBtn) {{
      heroConnectBtn.addEventListener('click', connectByHeroRemoteCode);
    }}
    if (heroCodeInp) {{
      heroCodeInp.addEventListener('keydown', (e) => {{ if (e.key === 'Enter') connectByHeroRemoteCode(); }});
    }}
    if (heroPwdInp) {{
      heroPwdInp.addEventListener('keydown', (e) => {{ if (e.key === 'Enter') connectByHeroRemoteCode(); }});
    }}

    const btnTempPwSave = document.getElementById('btn-lh-temp-pw-save');
    if (btnTempPwSave) {{
      btnTempPwSave.addEventListener('click', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const inp = document.getElementById('lh-temp-password');
        const pw = inp ? inp.value.trim() : '';
        if (pw.length < 4 || pw.length > 32) {{
          toast(isZh ? '临时密码长度需在 4 到 32 位之间' : 'Temp password must be 4-32 chars', true);
          return;
        }}
        btnTempPwSave.disabled = true;
        try {{
          const res = await api('local-host/set-temp-password', {{ password: pw }});
          if (res && res.tempPassword && inp) inp.value = res.tempPassword;
          toast(isZh ? '临时密码已修改并生效' : 'Temporary password updated');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnTempPwSave.disabled = false; }}
      }});
    }}
    const btnTempPwCopy = document.getElementById('btn-lh-temp-pw-copy');
    if (btnTempPwCopy) {{
      btnTempPwCopy.addEventListener('click', () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        copyInputValue(
          'lh-temp-password',
          isZh ? '暂无临时密码可复制' : 'No temporary password to copy',
          isZh ? '已复制临时密码' : 'Temporary password copied'
        );
      }});
    }}
    const btnTempPwRotate = document.getElementById('btn-lh-temp-pw-rotate');
    if (btnTempPwRotate) {{
      btnTempPwRotate.addEventListener('click', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        btnTempPwRotate.disabled = true;
        try {{
          const res = await api('local-host/rotate-temp-password', {{}});
          if (res && res.tempPassword) {{
            const inp = document.getElementById('lh-temp-password');
            if (inp) inp.value = res.tempPassword;
          }}
          toast(isZh ? '临时密码已刷新' : 'Temporary password rotated');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
        finally {{ btnTempPwRotate.disabled = false; }}
      }});
    }}
    const selTempPwRot = document.getElementById('lh-temp-pw-rotation');
    const inpTempPwRotMins = document.getElementById('lh-temp-pw-rotation-mins');
    const btnTempPwRotSave = document.getElementById('btn-lh-temp-pw-rotation-save');
    if (selTempPwRot) {{
      selTempPwRot.addEventListener('change', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const mode = selTempPwRot.value;
        const showCustom = mode === 'customMinutes';
        if (inpTempPwRotMins) inpTempPwRotMins.style.display = showCustom ? '' : 'none';
        if (btnTempPwRotSave) btnTempPwRotSave.style.display = showCustom ? '' : 'none';
        try {{
          const payload = showCustom
            ? {{ mode, minutes: Math.max(1, Math.min(1440, parseInt((inpTempPwRotMins && inpTempPwRotMins.value) || '30', 10) || 30)) }}
            : {{ mode }};
          await api('local-host/set-temp-password-rotation', payload);
          toast(isZh ? '已更新临时密码切换策略' : 'Temporary password rotation policy updated');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
      }});
    }}
    if (btnTempPwRotSave) {{
      btnTempPwRotSave.addEventListener('click', async () => {{
        const isZh = CURRENT_LANG.startsWith('zh');
        const mins = parseInt((inpTempPwRotMins && inpTempPwRotMins.value) || '', 10);
        if (!Number.isFinite(mins) || mins < 1 || mins > 1440) {{
          toast(isZh ? '请输入 1 到 1440 之间的分钟数' : 'Minutes must be 1-1440', true);
          return;
        }}
        try {{
          await api('local-host/set-temp-password-rotation', {{ mode: 'customMinutes', minutes: mins }});
          toast(isZh ? '已保存临时密码切换间隔' : 'Rotation interval saved');
          await refreshLocalHost();
        }} catch (e) {{ toast(e.message, true); }}
      }});
    }}
    document.getElementById('btn-lh-invite-enable').addEventListener('click', async () => {{
      try {{ await api('local-host/invite', {{ action: 'enable' }}); toast('Invite enabled'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-invite-rotate').addEventListener('click', async () => {{
      try {{ await api('local-host/invite', {{ action: 'rotate' }}); toast('Invite rotated'); await refreshLocalHost(); }} catch (e) {{ toast(e.message, true); }}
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
    function syncLocalHostPasswordBadge(isSet) {{
      const badges = document.getElementById('lh-status-badges');
      if (!badges) return;
      const pwBadge = badges.querySelector('[data-lh-pw-badge]')
        || Array.from(badges.querySelectorAll('.pl-badge')).find(el => el.textContent.includes('Password:'));
      if (pwBadge) {{
        pwBadge.textContent = isSet ? 'Password: Set' : 'Password: Open';
        pwBadge.classList.toggle('ok', !!isSet);
      }}
    }}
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
        syncLocalHostPasswordBadge(true);
        toast(alreadySet ? '本机访问密码已更新，已断开当前远端连接' : '本机访问密码已设置');
        await refreshLocalHost();
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-lh-pw-clear').addEventListener('click', async () => {{
      const alreadySet = document.getElementById('lh-status-badges').textContent.includes('Password: Set');
      if (alreadySet && !window.__PIULINK_AUTOMATION__ && !window.confirm('确定清除本机访问密码并切换为无密码状态吗？')) {{
        return;
      }}
      try {{
        await api('local-host/access-password', {{ action: 'clear' }});
        syncLocalHostPasswordBadge(false);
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
    document.getElementById('btn-file-upload').addEventListener('click', async () => {{
      const btn = document.getElementById('btn-file-upload');
      const hostUuid = document.getElementById('file-target-host').value;
      const localPath = document.getElementById('file-local-path').value.trim();
      if (!localPath) {{
        toast(CURRENT_LANG.startsWith('zh') ? '请先输入本地文件路径' : 'Please enter a local file path', true);
        return;
      }}
      btn.disabled = true;
      setFileTransferStatus(CURRENT_LANG.startsWith('zh') ? '正在通过 mTLS 上传文件…' : 'Uploading file over mTLS…');
      try {{
        const res = await api('files/upload', {{ hostUuid, localPath }});
        const name = res.upload ? res.upload.fileName : localPath;
        toast((CURRENT_LANG.startsWith('zh') ? '上传完成: ' : 'Uploaded: ') + name);
        await refreshFiles();
      }} catch (e) {{
        toast(e.message, true);
        await refreshFiles().catch(() => {{}});
      }} finally {{
        btn.disabled = false;
        setFileTransferStatus('');
      }}
    }});
    document.getElementById('btn-remote-roots').addEventListener('click', loadRemoteRoots);
    document.getElementById('btn-remote-refresh').addEventListener('click', () => {{
      if (REMOTE_BROWSE_PATH) loadRemoteDir(REMOTE_BROWSE_PATH);
      else loadRemoteRoots();
    }});
    document.getElementById('btn-remote-up').addEventListener('click', () => {{
      if (REMOTE_PARENT_PATH) loadRemoteDir(REMOTE_PARENT_PATH);
    }});
    document.getElementById('btn-file-enqueue').addEventListener('click', async () => {{
      const isZh = CURRENT_LANG.startsWith('zh');
      const hostUuid = document.getElementById('file-target-host').value;
      const localPath = document.getElementById('file-local-path').value.trim();
      if (!localPath) {{
        toast(isZh ? '请先输入本地文件路径' : 'Please enter a local file path', true);
        return;
      }}
      try {{
        await api('files/enqueue', {{ hostUuid, localPath }});
        toast(isZh ? '已加入后台上传队列' : 'Added to background upload queue');
        await refreshFiles();
      }} catch (e) {{
        toast(e.message, true);
      }}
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
    const resPresetEl = document.getElementById('pref-res-preset');
    const prefWEl = document.getElementById('pref-width');
    const prefHEl = document.getElementById('pref-height');
    if (resPresetEl) {{
      resPresetEl.addEventListener('change', () => {{
        PREFS_EDIT_GEN += 1;
        if (resPresetEl.value === 'match_client') {{
          const screen = currentClientScreenSize();
          if (prefWEl) {{ prefWEl.value = String(screen.width); prefWEl.disabled = true; }}
          if (prefHEl) {{ prefHEl.value = String(screen.height); prefHEl.disabled = true; }}
        }} else {{
          if (prefWEl) prefWEl.disabled = false;
          if (prefHEl) prefHEl.disabled = false;
          if (resPresetEl.value !== 'custom') {{
            const [w, h] = resPresetEl.value.split('x');
            if (prefWEl) prefWEl.value = w;
            if (prefHEl) prefHEl.value = h;
          }}
        }}
      }});
    }}
    if (prefWEl) prefWEl.addEventListener('input', () => {{ PREFS_EDIT_GEN += 1; syncResPreset('fixed'); }});
    if (prefHEl) prefHEl.addEventListener('input', () => {{ PREFS_EDIT_GEN += 1; syncResPreset('fixed'); }});
    const prefCursorScaleEl = document.getElementById('pref-cursor-scale');
    const prefCursorScaleValEl = document.getElementById('pref-cursor-scale-val');
    if (prefCursorScaleEl) {{
      prefCursorScaleEl.addEventListener('input', () => {{
        PREFS_EDIT_GEN += 1;
        const val = Math.min(200, Math.max(1, Math.round(Number(prefCursorScaleEl.value) || 100)));
        if (prefCursorScaleValEl) prefCursorScaleValEl.textContent = `${{val}}%`;
      }});
    }}
    ['pref-fps', 'pref-bitrate', 'pref-codec', 'pref-audio', 'pref-pacing', 'pref-hdr'].forEach((id) => {{
      const el = document.getElementById(id);
      if (el) {{
        const evt = (el.tagName === 'SELECT' || el.type === 'checkbox') ? 'change' : 'input';
        el.addEventListener(evt, () => {{ PREFS_EDIT_GEN += 1; }});
      }}
    }});
    document.getElementById('btn-prefs-save').addEventListener('click', async () => {{
      const isZh = CURRENT_LANG.startsWith('zh');
      const isMatchClient = resPresetEl && resPresetEl.value === 'match_client';
      const w = Number(document.getElementById('pref-width').value);
      const h = Number(document.getElementById('pref-height').value);
      const fps = Number(document.getElementById('pref-fps').value);
      const bitrateKbps = Number(document.getElementById('pref-bitrate').value);
      if (!isMatchClient && (!Number.isInteger(w) || !Number.isInteger(h) || w < 320 || w > 7680 || h < 320 || h > 7680 || w % 2 !== 0 || h % 2 !== 0)) {{
        toast(isZh ? '分辨率须为偶数宽高（320–7680）' : 'Resolution must be even integers (320–7680)', true);
        return;
      }}
      if (!Number.isInteger(fps) || fps < 15 || fps > 240) {{
        toast(isZh ? '帧率须为 15–240 的整数' : 'FPS must be an integer between 15 and 240', true);
        return;
      }}
      if (!Number.isInteger(bitrateKbps) || bitrateKbps < 500 || bitrateKbps > 150000) {{
        toast(isZh ? '码率须为 500–150000 kbps 的整数' : 'Bitrate must be an integer between 500 and 150000 kbps', true);
        return;
      }}
      const resolutionMode = resPresetEl && resPresetEl.value === 'match_client' ? 'match_client' : 'fixed';
      const submittedGen = PREFS_EDIT_GEN;
      try {{
        const cursorScalePercent = prefCursorScaleEl
          ? Math.min(200, Math.max(1, Math.round(Number(prefCursorScaleEl.value) || 100)))
          : 100;
        const payload = {{
          resolutionMode: isMatchClient ? 'match_client' : 'fixed',
          fps,
          bitrateKbps,
          codec: document.getElementById('pref-codec').value,
          audioConfig: document.getElementById('pref-audio').value,
          framePacing: document.getElementById('pref-pacing').value,
          hdrEnabled: document.getElementById('pref-hdr').checked,
          cursorScalePercent
        }};
        if (!isMatchClient) {{
          payload.width = w;
          payload.height = h;
        }}
        const saved = await api('prefs/save', payload);
        if (PREFS_EDIT_GEN === submittedGen) {{
          syncResPreset((saved && saved.resolutionMode) ? saved.resolutionMode : resolutionMode);
        }}
        const sync = saved && saved.liveBitrateSync ? saved.liveBitrateSync : null;
        const appliedCount = sync && Array.isArray(sync.appliedSessionIds) ? sync.appliedSessionIds.length : 0;
        const skippedCount = sync && Array.isArray(sync.skippedOverriddenSessionIds) ? sync.skippedOverriddenSessionIds.length : 0;
        if (saved && saved.ipcDeferred) {{
          const note = saved.ipcNote ? ` (${{saved.ipcNote}})` : '';
          toast(
            isZh
              ? `全局偏好已保存，部分会话码率热更新失败${{note}}`
              : `Global preferences saved; live bitrate update failed for some sessions${{note}}`,
            true
          );
        }} else if (appliedCount > 0 && skippedCount > 0) {{
          toast(
            isZh
              ? `全局偏好已保存，已同步 ${{appliedCount}} 个会话，跳过 ${{skippedCount}} 个主机独立码率会话`
              : `Preferences saved; synced ${{appliedCount}} session(s), skipped ${{skippedCount}} host-overridden session(s)`
          );
        }} else if (appliedCount > 0) {{
          toast(
            isZh
              ? `全局偏好已保存，已实时应用到 ${{appliedCount}} 个运行中会话`
              : `Preferences saved and applied to ${{appliedCount}} active session(s)`
          );
        }} else if (skippedCount > 0) {{
          toast(
            isZh
              ? `全局偏好已保存（${{skippedCount}} 个运行中会话保留主机独立码率）`
              : `Global preferences saved (${{skippedCount}} active session(s) kept per-host bitrate)`
          );
        }} else {{
          toast(isZh ? '串流偏好已保存' : 'Stream preferences saved');
        }}
        if (ACTIVE_SESSIONS.length > 0) {{
          refreshSessions().catch(() => {{}});
        }}
      }} catch (e) {{ toast(e.message, true); }}
    }});
    document.getElementById('btn-diag-refresh').addEventListener('click', refreshDiagnostics);
    [
      ['pref-smart-super-screen', 'smartSuperScreen'],
      ['pref-privacy-screen', 'privacyScreen'],
      ['pref-lock-on-disconnect', 'lockOnDisconnect'],
      ['pref-capture-system-keys', 'captureSystemKeys'],
      ['pref-sync-clipboard', 'syncClipboard'],
    ].forEach(([elId, key]) => {{
      const el = document.getElementById(elId);
      if (el) {{
        el.addEventListener('change', async () => {{
          const isZh = CURRENT_LANG.startsWith('zh');
          try {{
            const savedUi = await api('ui-prefs', {{ [key]: !!el.checked }});
            syncInStreamControlsFromPrefs(null, savedUi);
            const isLiveSynced = key === 'privacyScreen' || key === 'lockOnDisconnect';
            if (savedUi && savedUi.ipcDeferred) {{
              const note = savedUi.ipcNote ? ` (${{savedUi.ipcNote}})` : '';
              toast(
                isZh
                  ? `偏好已保存，当前会话延后生效${{note}}`
                  : `Preference saved; deferred for active session${{note}}`
              );
            }} else if (isLiveSynced && activeControlSessionId()) {{
              toast(isZh ? '偏好已保存，已应用到当前会话' : 'Preference saved and applied to active session');
            }} else {{
              toast(isZh ? '偏好已保存' : 'Preference saved');
            }}
          }} catch (e) {{
            el.checked = !el.checked;
            toast(e.message, true);
          }}
        }});
      }}
    }});

    // ===== Linux Host First-Install Onboarding Wizard =====
    let obStep = 0;
    const OB_STEPS = ['1. 功能总览', '2. 局域网连接', '3. 异地 P2P'];
    const OB_TITLES = [
      '欢迎使用 PiuLink Linux · 核心功能一览',
      '第一步先试：局域网（同 Wi-Fi）连接',
      '第二步进阶：异地 P2P 穿透直连'
    ];
    const OB_NEXT = [
      '下一步：局域网连接 →',
      '下一步：异地 P2P 连接 →',
      '开始使用 PiuLink'
    ];

    function obCard(title, body, extraHtml = '') {{
      return `<div style="padding:13px 15px;border-radius:12px;margin-bottom:10px;background:var(--soft);border:1px solid var(--line);">
        <div style="font-size:13.5px;font-weight:620;margin-bottom:4px;color:var(--text);">${{title}}</div>
        <div class="pl-muted" style="font-size:12.5px;line-height:1.65;">${{body}}</div>
        ${{extraHtml}}
      </div>`;
    }}

    function renderHostOnboarding() {{
      const maxStep = OB_STEPS.length - 1;
      const s = Math.max(0, Math.min(maxStep, obStep));
      document.getElementById('ob-step-counter').textContent = `第 ${{s + 1}} 步 / 共 ${{OB_STEPS.length}} 步`;
      document.getElementById('ob-step-title').textContent = OB_TITLES[s];
      document.getElementById('btn-ob-next').textContent = OB_NEXT[s];
      document.getElementById('btn-ob-prev').style.display = s > 0 ? '' : 'none';
      document.getElementById('btn-ob-skip').style.display = '';
      document.getElementById('btn-ob-close').style.display = '';

      const badge = document.getElementById('ob-badge');
      badge.style.background = 'var(--tint)';
      badge.style.border = '1px solid transparent';
      badge.style.color = 'var(--blue)';
      badge.textContent = '随时可跳过 · 可在「设置 → 本机被控 → 新手引导」再次查看';

      document.getElementById('ob-pills').innerHTML = OB_STEPS.map((label, i) => {{
        const st = i === s
          ? 'background:var(--accent);color:#fff;border:1px solid var(--accent);font-weight:600;'
          : i < s
            ? 'background:var(--mint);color:var(--live);border:1px solid transparent;'
            : 'background:var(--soft);color:var(--sub);border:1px solid var(--line);';
        return `<span style="font-size:11.5px;padding:4px 9px;border-radius:8px;${{st}}">${{escapeHtml(label)}}</span>`;
      }}).join('');

      let html = '';
      if (s === 0) {{
        html = '<p class="pl-muted" style="margin:0 0 10px;">这台 Linux 电脑同时支持控制其他电脑与作为被控端接收连接，快速了解核心用法：</p>' +
          obCard('1. 被控服务与会话模式（Desktop / Niri / Headless）', '内置纯 Rust 串流引擎，支持 X11 / Wayland / Niri / 无头模式，低延迟硬件编码桌面画面。') +
          obCard('2. 连接访问密码与设备授权', '在「本机被控」设置连接访问密码，或在新设备首次连接时弹窗确认，支持随时管理已授权设备。') +
          obCard('3. 异地 P2P 远程邀请链接', '无需公网 IP 或路由器端口映射，一键开启 P2P 邀请链接，出门在外也能直接加密连回本机。') +
          obCard('4. 虚拟驱动与外设引导（虚拟屏 / 虚拟麦克风 / 虚拟扬声器）', '在「本机被控」可一键检测并引导配置 VKMS 虚拟显示器、PipeWire / PulseAudio 虚拟麦克风与虚拟扬声器，以及 /dev/uinput 虚拟输入权限。');
      }} else if (s === 1) {{
        html = obCard('为什么先试局域网（同 Wi-Fi）连接？', '手机和电脑连在同一个路由器/Wi-Fi 下延迟最低、最稳，建议首次使用先在局域网跑通，再试异地 P2P。') +
          obCard('第 1 步：启动「本机被控」并选择会话模式', '进入「设置 → 本机被控」，按当前桌面环境选择 Desktop / Niri / Headless，并点击「启动被控端」。') +
          obCard('第 2 步：在客户端连接本机', '在手机、平板或另一台电脑打开 PiuLink，同一局域网会自动发现本机，或手动输入本机 IP（默认端口 48989）。') +
          obCard('第 3 步：完成访问密码或弹窗授权', '输入在本机设置的连接密码，或在「待确认设备连接」点击批准，即可选择 Desktop 开始串流。');
      }} else {{
        html = obCard('出门在外怎么连回这台 Linux？用 P2P 打洞直连！', '无需公网 IP，也不需要路由器端口映射，通过 P2P 邀请链接即可跨网加密直连。') +
          obCard('第 1 步：先设置「连接访问密码」', '在「设置 → 本机被控」保存一个 8 位以上的连接密码，保障异地连接安全。') +
          obCard('第 2 步：开启并复制「远程邀请链接 (P2P)」', '点击「开启邀请」生成链接并复制（随时可「轮换」或「关闭」使旧链接失效）。') +
          obCard('第 3 步：在客户端粘贴邀请链接', '在客户端点击「粘贴邀请链接」，首次连接输入刚才设置的访问密码即可跨网直连。');
      }}

      const bodyEl = document.getElementById('ob-body');
      bodyEl.innerHTML = html;
      bodyEl.scrollTop = 0;
    }}

    function openHostOnboarding() {{
      obStep = 0;
      renderHostOnboarding();
      document.getElementById('modal-host-onboarding').style.display = 'flex';
    }}

    async function closeHostOnboarding(markComplete) {{
      document.getElementById('modal-host-onboarding').style.display = 'none';
      if (markComplete) {{
        try {{ await api('onboarding/complete', {{}}); }} catch (_) {{}}
      }}
    }}

    document.getElementById('btn-lh-onboarding').addEventListener('click', () => openHostOnboarding());
    document.getElementById('btn-ob-skip').addEventListener('click', () => closeHostOnboarding(true));
    document.getElementById('btn-ob-close').addEventListener('click', () => closeHostOnboarding(true));
    document.getElementById('btn-ob-prev').addEventListener('click', () => {{
      if (obStep > 0) {{ obStep -= 1; renderHostOnboarding(); }}
    }});
    document.getElementById('btn-ob-next').addEventListener('click', async () => {{
      if (obStep < OB_STEPS.length - 1) {{
        obStep += 1;
        renderHostOnboarding();
        return;
      }}
      await closeHostOnboarding(true);
      toast('已完成新手引导');
    }});
    const modalCancelButtons = {{
      'modal-add-host': 'btn-cancel-add-host',
      'modal-invite': 'btn-cancel-invite',
      'modal-authorize': 'btn-cancel-auth',
      'modal-history': 'btn-close-history-modal'
    }};
    for (const [id, button] of Object.entries(modalCancelButtons)) {{
      const modal = document.getElementById(id);
      modal?.addEventListener('click', e => {{
        if (e.target === modal) document.getElementById(button)?.click();
      }});
    }}
    document.addEventListener('keydown', e => {{
      if (e.isComposing || e.defaultPrevented) return;
      const visible = Array.from(document.querySelectorAll('.pl-modal'))
        .filter(m => m.style.display === 'flex').pop();
      if (!visible) return;
      if (e.key === 'Escape') {{
        e.preventDefault();
        if (visible.id === 'modal-host-onboarding') closeHostOnboarding(true);
        else document.getElementById(modalCancelButtons[visible.id])?.click();
      }} else if (e.key === 'Enter' && !e.repeat && visible.id === 'modal-authorize'
          && e.target?.id === 'auth-password-input') {{
        e.preventDefault();
        document.getElementById('btn-submit-auth-password')?.click();
      }}
    }});

    function escapeHtml(s) {{
      return String(s || '').replace(/[&<>"']/g, c => ({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]));
    }}

    applyTheme(CURRENT_THEME);
    applyI18n();
    if (TOKEN) {{
      refreshHosts().catch(() => {{}});
      refreshLocalHost().catch(() => {{}});
      if (!SMOKE && !VERIFY_ALL_BUTTONS) {{
        api('onboarding/status').then(r => {{
          if (r && r.firstInstallPending) openHostOnboarding();
        }}).catch(() => {{}});
      }}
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

            // 20. Local host start/recover button (always-on host service; no manual stop button)
            clickEl(document.querySelector('.pl-nav-btn[data-tab="local-host"]'));
            await sleep(150);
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
  (function initPiuLinkNotices() {{
    const stack = document.getElementById('pl-notices-stack');
    if (!stack || typeof api !== 'function') return;
    let state = {{ announcements: [], update: null }};
    const escHtml = (s) => String(s || '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&#39;');
    const safeHttpsUrl = (u) => {{
      const s = String(u || '').trim();
      try {{
        const parsed = new URL(s);
        if (parsed.protocol === 'https:' || parsed.protocol === 'http:') return parsed.href;
      }} catch (_e) {{}}
      return 'https://blog.atipiu.org/piulink/';
    }};
    function render() {{
      const parts = [];
      if (state.update && state.update.version) {{
        const v = escHtml(state.update.version);
        const cur = escHtml(state.update.currentVersion || '');
        const url = escHtml(safeHttpsUrl(state.update.url));
        parts.push(
          `<div class="p-update-banner" role="status">` +
            `<div class="p-notice-copy">` +
              `<div class="p-notice-title">发现新版本 v${{v}}</div>` +
              `<div class="p-notice-body">当前版本 v${{cur}}，建议前往下载页更新以获取最新修复。</div>` +
            `</div>` +
            `<div class="p-notice-actions">` +
              `<button class="p-btn p-primary p-notice-btn" type="button" data-download-update>下载并校验</button><a class="p-btn p-secondary p-notice-btn" href="${{url}}" target="_blank" rel="noopener">版本说明</a>` +
              `<button class="p-btn p-secondary p-notice-btn" type="button" data-skip-ver="${{v}}">跳过此版本</button>` +
            `</div>` +
          `</div>`
        );
      }}
      for (const item of (state.announcements || []).slice(0, 1)) {{
        const id = escHtml(item.id);
        parts.push(
          `<div class="p-announcement-card" role="note">` +
            `<div class="p-notice-copy">` +
              `<div class="p-notice-title">${{escHtml(item.title)}}</div>` +
              `<div class="p-notice-body">${{escHtml(item.body)}}</div>` +
            `</div>` +
            `<button class="p-notice-close" type="button" aria-label="关闭公告" data-dismiss-ann="${{id}}">×</button>` +
          `</div>`
        );
      }}
      if (!parts.length) {{
        stack.style.display = 'none';
        stack.innerHTML = '';
        return;
      }}
      stack.innerHTML = parts.join('');
      stack.style.display = 'flex';
      stack.querySelectorAll('[data-dismiss-ann]').forEach((btn) => {{
        btn.addEventListener('click', async () => {{
          const clickedId = btn.getAttribute('data-dismiss-ann');
          const ids = Array.from(new Set([
            ...(state.announcements || []).map((a) => a && a.id).filter(Boolean),
            ...(clickedId ? [clickedId] : []),
          ]));
          btn.disabled = true;
          try {{
            for (const id of ids) {{
              await api('notices/dismiss', {{ id }});
            }}
            state.announcements = [];
            render();
          }} catch (e) {{
            btn.disabled = false;
            toast('关闭公告失败: ' + (e && e.message ? e.message : String(e)), true);
          }}
        }});
      }});
      const download = stack.querySelector('[data-download-update]');
      download?.addEventListener('click', async () => {{
        const release = state.update;
        if (!release) return;
        download.disabled = true;
        const zh = CURRENT_LANG.startsWith('zh');
        download.textContent = zh ? '下载并校验中…' : 'Downloading and verifying…';
        try {{
          const result = await api('notices/download-update', {{
            version: release.version, sha256: release.sha256
          }});
          const info = stack.querySelector('.p-update-banner .p-notice-body');
          if (info) info.textContent = (zh ? '已校验并保存到 ' : 'Verified and saved to ') + result.path;
          download.textContent = zh ? '已下载' : 'Downloaded';
        }} catch (e) {{
          download.disabled = false;
          download.textContent = zh ? '重试' : 'Retry';
          toast(e.message, true);
        }}
      }});
      stack.querySelectorAll('[data-skip-ver]').forEach((btn) => {{
        btn.addEventListener('click', async () => {{
          const version = btn.getAttribute('data-skip-ver');
          btn.disabled = true;
          try {{
            await api('notices/skip-update', {{ version }});
            state.update = null;
            render();
          }} catch (e) {{
            btn.disabled = false;
            toast('跳过版本失败: ' + (e && e.message ? e.message : String(e)), true);
          }}
        }});
      }});
    }}
    api('notices/fetch', {{ lang: (typeof CURRENT_LANG === 'string' && CURRENT_LANG) || 'zh-CN' }})
      .then((res) => {{
        if (res && typeof res === 'object') {{
          state.announcements = Array.isArray(res.announcements) ? res.announcements : [];
          state.update = (res.update && res.update.version) ? res.update : null;
          render();
        }}
      }})
      .catch(() => {{}});
  }})();
  }})();
  </script>
</body>
</html>
"#
    )
}