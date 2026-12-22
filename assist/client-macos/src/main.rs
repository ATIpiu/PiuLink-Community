mod agent;

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::sync::OnceLock;

use agent::MacAgentController;

static CONTROLLER: OnceLock<MacAgentController> = OnceLock::new();

extern "C" {
    fn piulink_macos_run(machine_name: *const c_char, preview_mode: i32) -> i32;
    fn piulink_ui_show_error(title: *const c_char, message: *const c_char);
}

#[no_mangle]
pub extern "C" fn piulink_rust_start_assist() -> u64 {
    let ctrl = CONTROLLER.get_or_init(MacAgentController::new);
    match ctrl.start() {
        Ok(gen) => gen,
        Err(err) => {
            let t = CString::new("启动失败").unwrap();
            let m = CString::new(err).unwrap_or_else(|_| CString::new("启动底层通道失败").unwrap());
            unsafe { piulink_ui_show_error(t.as_ptr(), m.as_ptr()) };
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn piulink_rust_cleanup_assist() {
    if let Some(ctrl) = CONTROLLER.get() {
        ctrl.cleanup();
    }
}

fn main() {
    let _ = CONTROLLER.get_or_init(MacAgentController::new);
    let preview = std::env::args().any(|a| a == "--preview");
    let host = MacAgentController::machine_name();
    let c_host = CString::new(host).unwrap_or_else(|_| CString::new("Mac").unwrap());
    let _ = CStr::from_bytes_with_nul(b"ok\0");
    unsafe {
        piulink_macos_run(c_host.as_ptr(), if preview { 1 } else { 0 });
    }
    piulink_rust_cleanup_assist();
}
