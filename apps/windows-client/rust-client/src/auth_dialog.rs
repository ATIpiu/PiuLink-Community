use std::ptr::{addr_of_mut, null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{EnableWindow, SetFocus},
        WindowsAndMessaging::*,
    },
};

const PASSWORD_EDIT: u16 = 101;
const STATUS: u16 = 102;
const APPROVE_ONCE: u16 = 103;
const MAX_PASSWORD_UNITS: usize = 128;
const EM_SETLIMITTEXT: u32 = 0x00c5;
const SS_NOPREFIX: u32 = 0x0080;

pub enum Choice {
    Cancel,
    Once,
    Password(String),
}

/// Shows the system modal authorization dialog from the thread owning `parent`.
///
/// # Safety
/// `parent` must be a live window owned by the calling thread. The nested message
/// loop can dispatch other messages to that thread while the dialog is open.
pub unsafe fn authorize(parent: HWND, host: &str, fingerprint: &str, status: &str) -> Choice {
    if parent.is_null() || IsWindow(parent) == 0 {
        return Choice::Cancel;
    }
    let template = authorization_template(host, fingerprint, status);
    let mut choice = Choice::Cancel;
    DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        template.as_ptr().cast(),
        parent,
        Some(dialog_proc),
        addr_of_mut!(choice) as LPARAM,
    );
    choice
}

unsafe extern "system" fn dialog_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam);
            let field = GetDlgItem(dialog, i32::from(PASSWORD_EDIT));
            SendMessageW(field, EM_SETLIMITTEXT, MAX_PASSWORD_UNITS, 0);
            EnableWindow(GetDlgItem(dialog, IDOK), 0);
            SetFocus(field);
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xffff) as u16;
            let notification = (wparam >> 16) as u32 & 0xffff;
            match id {
                PASSWORD_EDIT if notification == EN_CHANGE => {
                    let field = GetDlgItem(dialog, i32::from(PASSWORD_EDIT));
                    let length = GetWindowTextLengthW(field);
                    EnableWindow(
                        GetDlgItem(dialog, IDOK),
                        i32::from((1..=MAX_PASSWORD_UNITS as i32).contains(&length)),
                    );
                    1
                }
                id if id == IDOK as u16 => {
                    submit_password(dialog);
                    1
                }
                APPROVE_ONCE => {
                    finish(dialog, Choice::Once);
                    1
                }
                id if id == IDCANCEL as u16 => {
                    finish(dialog, Choice::Cancel);
                    1
                }
                _ => 0,
            }
        }
        WM_CLOSE => {
            finish(dialog, Choice::Cancel);
            1
        }
        _ => 0,
    }
}

unsafe fn submit_password(dialog: HWND) {
    let field = GetDlgItem(dialog, i32::from(PASSWORD_EDIT));
    let length = GetWindowTextLengthW(field);
    if !(1..=MAX_PASSWORD_UNITS as i32).contains(&length) {
        return;
    }
    let mut units = [0u16; MAX_PASSWORD_UNITS + 1];
    let copied = GetWindowTextW(field, units.as_mut_ptr(), units.len() as i32);
    let password = (copied == length)
        .then(|| String::from_utf16(&units[..length as usize]).ok())
        .flatten();
    for unit in &mut units {
        std::ptr::write_volatile(unit, 0);
    }
    if let Some(password) = password {
        finish(dialog, Choice::Password(password));
    } else {
        SetWindowTextW(field, [0u16].as_ptr());
        let error: Vec<_> = "密码包含无效字符，请重新输入。"
            .encode_utf16()
            .chain([0])
            .collect();
        SetDlgItemTextW(dialog, i32::from(STATUS), error.as_ptr());
        SetFocus(field);
    }
}

unsafe fn finish(dialog: HWND, choice: Choice) {
    let slot = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Choice;
    if !slot.is_null() {
        *slot = choice;
    }
    SetDlgItemTextW(dialog, i32::from(PASSWORD_EDIT), [0u16].as_ptr());
    EndDialog(dialog, 0);
}

fn authorization_template(host: &str, fingerprint: &str, status: &str) -> Vec<u32> {
    const BUTTON: u16 = 0x0080;
    const EDIT: u16 = 0x0081;
    const STATIC: u16 = 0x0082;
    let access_prompt = format!("要连接的电脑　{}", field_text(host, 100));
    let fingerprint = field_text(fingerprint, 140);
    let fingerprint_label = if fingerprint.is_empty() {
        String::new()
    } else {
        format!("主机指纹　{fingerprint}")
    };
    let status = field_text(status, 160);
    let status = if status.is_empty() {
        "输入远控密码，或请求主机仅授权本次连接。"
    } else {
        &status
    };

    let controls = [
        (
            STATIC,
            u16::MAX,
            SS_NOPREFIX,
            [12, 10, 278, 18],
            access_prompt.as_str(),
        ),
        (
            STATIC,
            u16::MAX,
            SS_NOPREFIX,
            [12, 33, 278, 22],
            fingerprint_label.as_str(),
        ),
        (STATIC, STATUS, SS_NOPREFIX, [12, 59, 278, 21], status),
        (STATIC, u16::MAX, SS_NOPREFIX, [12, 88, 278, 10], "远控密码"),
        (
            EDIT,
            PASSWORD_EDIT,
            WS_TABSTOP | WS_BORDER | ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32,
            [12, 102, 278, 15],
            "",
        ),
        (
            BUTTON,
            IDOK as u16,
            WS_TABSTOP | WS_DISABLED | BS_DEFPUSHBUTTON as u32,
            [73, 130, 64, 17],
            "使用密码",
        ),
        (
            BUTTON,
            APPROVE_ONCE,
            WS_TABSTOP,
            [142, 130, 86, 17],
            "请求一次授权",
        ),
        (
            BUTTON,
            IDCANCEL as u16,
            WS_TABSTOP,
            [233, 130, 57, 17],
            "取消",
        ),
    ];

    let mut words = Vec::new();
    push_dword(
        &mut words,
        WS_POPUP
            | WS_CAPTION
            | WS_SYSMENU
            | DS_MODALFRAME as u32
            | DS_SETFONT as u32
            | DS_CENTER as u32,
    );
    push_dword(&mut words, 0);
    words.extend([controls.len() as u16, 0, 0, 302, 158, 0, 0]);
    push_text(&mut words, "PiuLink · 连接授权");
    words.push(9);
    push_text(&mut words, "Segoe UI");

    for (class, id, style, bounds, title) in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        push_dword(&mut words, WS_CHILD | WS_VISIBLE | style);
        push_dword(&mut words, 0);
        words.extend(bounds);
        words.extend([id, u16::MAX, class]);
        push_text(&mut words, title);
        words.push(0);
    }

    // User32 requires each control record and the template itself to be DWORD aligned.
    words
        .chunks(2)
        .map(|pair| u32::from(pair[0]) | (u32::from(*pair.get(1).unwrap_or(&0)) << 16))
        .collect()
}

pub(crate) fn field_text(text: &str, limit: usize) -> String {
    text.chars()
        .map(|character| {
            if character.is_control()
                || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                ' '
            } else {
                character
            }
        })
        .take(limit)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn push_dword(words: &mut Vec<u16>, value: u32) {
    words.extend([value as u16, (value >> 16) as u16]);
}

fn push_text(words: &mut Vec<u16>, value: &str) {
    words.extend(value.encode_utf16().chain([0]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_password_has_no_value_and_uses_the_native_masked_edit_style() {
        let template = authorization_template("Lab host", "test fingerprint", "密码错误，请重试");
        let words: Vec<_> = template
            .iter()
            .flat_map(|word| [*word as u16, (*word >> 16) as u16])
            .collect();
        assert_eq!(words[4], 8);
        let id = words
            .windows(3)
            .position(|item| item == [PASSWORD_EDIT, u16::MAX, 0x0081])
            .unwrap();
        let style = u32::from(words[id - 8]) | (u32::from(words[id - 7]) << 16);
        assert_eq!(style & ES_PASSWORD as u32, ES_PASSWORD as u32);
        assert_eq!(words[id + 3], 0);
    }

    #[test]
    fn remote_labels_cannot_inject_control_or_direction_changes() {
        assert_eq!(field_text("Lab\0\n\u{202e}Host", 20), "Lab   Host");
        assert_eq!(field_text("abcdef", 3), "abc");
    }
}
