use super::chrome::*;
use super::dialog::Dialog;
use super::system::wide;
use super::{access, authorized_devices};
use crate::window_style::Bounds;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::LPARAM,
    System::SystemServices::SS_CENTER,
    UI::{
        Input::KeyboardAndMouse::EnableWindow,
        WindowsAndMessaging::*,
    },
};

impl Dialog {
    pub(super) unsafe fn initialize_access(&mut self) {
        let frame = Bounds::new;
        let page = Some(Page::Access);
        self.button("刷新状态", ACCESS_REFRESH, frame(502, 22, 104, 34), page);
        self.button(
            "授权设备",
            authorized_devices::OPEN,
            frame(614, 22, 110, 34),
            page,
        );
        self.add(
            "STATIC",
            "正在读取本机接收状态…",
            0,
            ACCESS_INFO,
            frame(286, 92, 418, 24),
            page,
            Typography::Emphasis,
        );
        self.muted(
            "一键生成加密连接码或出示二维码，供其他手机、平板与电脑连接本机",
            frame(286, 118, 418, 20),
            page,
        );
        self.button("复制本机连接码", ACCESS_INVITE, frame(240, 160, 152, 36), page);
        self.button("显示二维码", ACCESS_QR, frame(402, 160, 116, 36), page);
        self.button("关闭邀请", ACCESS_STOP, frame(528, 160, 98, 36), page);
        self.button(
            "审核网络请求",
            ACCESS_APPROVE,
            frame(240, 212, 200, 34),
            page,
        );

        let qr = Some(Page::InviteCode);
        self.button("返回准入", ACCESS_BACK, frame(28, 22, 106, 34), qr);
        self.button("复制邀请链接", ACCESS_QR_COPY, frame(286, 462, 180, 36), qr);
        self.add(
            "STATIC",
            "使用 PiuLink 扫描二维码即可发起连接",
            WS_CHILD | SS_CENTER,
            0,
            frame(210, 434, 332, 22),
            qr,
            Typography::SmallMuted,
        );
        self.initialize_authorized_devices();
        self.access_controls();
    }

    pub(super) unsafe fn access_controls(&self) {
        let button = |id| GetDlgItem(self.hwnd, i32::from(id));
        let state = &self.access_state;
        let idle = self.cancellation.is_none();
        EnableWindow(button(authorized_devices::OPEN), i32::from(idle));
        let label = if state.link.is_some() {
            "复制邀请链接"
        } else if state.enabled {
            "正在准备邀请…"
        } else {
            "复制本机连接码"
        };
        set_text(button(ACCESS_INVITE), label);
        EnableWindow(
            button(ACCESS_INVITE),
            i32::from(idle && (state.link.is_some() || !state.enabled && state.ready)),
        );
        EnableWindow(button(ACCESS_STOP), i32::from(idle && state.enabled));
        EnableWindow(
            button(ACCESS_QR),
            i32::from(idle && (state.link.is_some() || (!state.enabled && state.ready))),
        );
        EnableWindow(
            button(ACCESS_QR_COPY),
            i32::from(idle && state.link.is_some()),
        );
        EnableWindow(
            button(ACCESS_APPROVE),
            i32::from(idle && state.approval.is_some()),
        );
    }

    pub(super) unsafe fn refresh_access(&mut self, quiet: bool) {
        let acknowledgement = if quiet {
            AccessReply::Quiet
        } else {
            AccessReply::Refreshed
        };
        self.start_access(access::Command::Status, acknowledgement, "");
    }

    pub(super) unsafe fn start_access(
        &mut self,
        command: access::Command,
        acknowledgement: AccessReply,
        message: &str,
    ) {
        let quiet = matches!(acknowledgement, AccessReply::Quiet);
        let Some(target) = self.local_access.clone() else {
            if !quiet {
                self.status("找不到本机安装的接收组件。");
            }
            return;
        };
        let status = if quiet { None } else { Some(message) };
        self.start_worker(status, move |cancelled| {
            let mut result = target.request(command, cancelled);
            if let Ok(ref mut state) = result {
                if matches!(acknowledgement, AccessReply::Enabled) && state.link.is_none() {
                    for _ in 0..16 {
                        if state.link.is_some() || cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(120));
                        if let Ok(next) = target.request(access::Command::Status, cancelled) {
                            *state = next;
                        }
                    }
                }
            }
            if quiet && result.is_err() {
                return Ok(Work::AccessUpdated(
                    access::State::default(),
                    AccessReply::Quiet,
                ));
            }
            result.map(|state| Work::AccessUpdated(state, acknowledgement))
        });
    }

    pub(super) unsafe fn load_languages(&mut self) {
        let Some(target) = self.local_access.clone() else {
            self.show_languages(None);
            return;
        };
        self.start_worker(None, move |stop| {
            let list = target
                .request(access::Command::Language, stop)
                .ok()
                .and_then(|state| state.languages);
            Ok(Work::Languages(list, false))
        });
    }

    pub(super) unsafe fn show_languages(&mut self, languages: Option<access::Languages>) {
        let field = GetDlgItem(self.hwnd, HOST_LANGUAGE as i32);
        SendMessageW(field, CB_RESETCONTENT, 0, 0);
        self.languages = languages;
        if let Some(list) = &self.languages {
            for (index, item) in list.options.iter().enumerate() {
                SendMessageW(
                    field,
                    CB_ADDSTRING,
                    0,
                    wide(&item.display_name).as_ptr() as LPARAM,
                );
                if item.code.eq_ignore_ascii_case(&list.selected) {
                    SendMessageW(field, CB_SETCURSEL, index, 0);
                }
            }
        } else {
            SendMessageW(
                field,
                CB_ADDSTRING,
                0,
                wide("接收组件暂不可用").as_ptr() as LPARAM,
            );
            SendMessageW(field, CB_SETCURSEL, 0, 0);
        }
        EnableWindow(field, i32::from(self.languages.is_some()));
        set_text(
            GetDlgItem(self.hwnd, SET_HOST_LANGUAGE as i32),
            if self.languages.is_some() {
                "应用语言"
            } else {
                "重试读取"
            },
        );
    }

    pub(super) unsafe fn set_host_language(&mut self) {
        let Some(list) = &self.languages else {
            self.load_languages();
            return;
        };
        let selected = SendMessageW(
            GetDlgItem(self.hwnd, HOST_LANGUAGE as i32),
            CB_GETCURSEL,
            0,
            0,
        );
        let Some(chosen) = list.options.get(selected as usize) else {
            return;
        };
        let Some(target) = self.local_access.clone() else {
            return;
        };
        let code = chosen.code.clone();
        self.started("正在应用本机服务语言…", move |stop| {
            let state = target.request(access::Command::SetLanguage(code), stop)?;
            let list = state.languages.ok_or("本机接收组件没有确认语言设置。")?;
            Ok(Work::Languages(Some(list), true))
        });
    }


    pub(super) unsafe fn copy_current_invite_link(&self) -> bool {
        let Some(link) = &self.access_state.link else {
            return false;
        };
        let sequence = windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber();
        crate::clipboard::exchange(self.hwnd, Some(sequence), Some(link))
            .is_some_and(|snapshot| snapshot.applied)
    }


    pub(super) unsafe fn access_invite(&mut self) {
        if self.access_state.link.is_some() {
            let applied = self.copy_current_invite_link();
            self.status(if applied {
                "已复制邀请链接，发送给可信接收人即可远程连接。"
            } else {
                "暂时无法写入剪贴板，请重试。"
            });
        } else if !self.access_state.enabled {
            self.pending_copy_invite = true;
            self.start_access(
                access::Command::Enable,
                AccessReply::Enabled,
                "正在生成并复制本机连接码…",
            );
        }
    }

    pub(super) unsafe fn open_qr_page_now(&mut self) {
        let Some(link) = &self.access_state.link else {
            return;
        };
        match qrcode::QrCode::new(link.as_bytes()) {
            Ok(code) => {
                self.invite_code = Some(code);
                self.status("");
                self.show(Page::InviteCode);
            }
            Err(_) => self.status("无法生成邀请二维码，可以复制邀请链接。"),
        }
    }

    pub(super) unsafe fn show_invite_code(&mut self) {
        if self.access_state.link.is_some() {
            self.open_qr_page_now();
        } else if !self.access_state.enabled {
            self.pending_show_qr = true;
            self.start_access(
                access::Command::Enable,
                AccessReply::Enabled,
                "正在准备连接二维码…",
            );
        }
    }

    pub(super) unsafe fn close_invite_code(&mut self) {
        self.invite_code = None;
        self.show(Page::Access);
    }

    pub(super) unsafe fn access_approve(&mut self) {
        let Some(request) = &self.access_state.approval else {
            return;
        };
        let label = request
            .label
            .chars()
            .filter(|ch| {
                !ch.is_control()
                    && !('\u{202a}'..='\u{202e}').contains(ch)
                    && !('\u{2066}'..='\u{2069}').contains(ch)
            })
            .collect::<String>();
        if confirm(
            self.hwnd,
            &format!("{label}\n\n仅在确认对方身份后允许此次请求。"),
            "审核网络请求",
        ) {
            self.start_access(
                access::Command::Approve(request.id),
                AccessReply::Approved,
                "正在确认网络请求…",
            );
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::Path,
        ptr::{null, null_mut},
        sync::{atomic::AtomicBool, Arc},
    };
    use windows_sys::Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::Input::KeyboardAndMouse::IsWindowEnabled,
    };
    use zeroize::Zeroizing;

    #[test]
    fn access_qr_copy_requires_idle_and_copy_log_rejects_empty_logs() {
        unsafe {
            let window = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("Settings fixture").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                752,
                580,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!window.is_null());
            let mut dialog = Dialog::new(
                window,
                null_mut(),
                Path::new("SettingsFixture.exe"),
                96,
                Page::Access,
                Context::Settings,
            );
            dialog.access_state.link = Some(Zeroizing::new("piulink://invite-test".into()));

            // Busy worker must disable ACCESS_QR_COPY even when link is present (B0414).
            dialog.cancellation = Some(Arc::new(AtomicBool::new(false)));
            dialog.access_controls();
            assert_eq!(
                IsWindowEnabled(GetDlgItem(window, i32::from(ACCESS_QR_COPY))),
                0
            );

            // Idle with link enables ACCESS_QR_COPY.
            dialog.cancellation = None;
            dialog.access_controls();
            assert_ne!(
                IsWindowEnabled(GetDlgItem(window, i32::from(ACCESS_QR_COPY))),
                0
            );

            // Empty log_view must report empty status instead of claiming copy succeeded (B0400).
            set_text(dialog.log_view, "   ");
            dialog.command(COPY_LOG);
            assert_eq!(get_text(dialog.status), "当前没有可复制的日志。");

            DestroyWindow(window);
        }
    }
}
