pub(super) fn render_script_wiring() -> String {
    format!(
        r#"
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
"#
    )
}