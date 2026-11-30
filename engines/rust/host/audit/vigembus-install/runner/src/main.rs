#[allow(dead_code)]
mod production {
    include!("../../../../src/vigembus_install.rs");
    pub(crate) mod expose {
        use super::*;
        pub fn outcome(mode: &str) -> Value {
            match mode {
                "missing" => install(),
                "zero" => installer_response(Ok(0)),
                "nonzero" => installer_response(Ok(1603)),
                "3010" => installer_response(Ok(3010)),
                "launch" => installer_response(Err(InstallerError::Launch(
                    windows_core::Error::from_hresult(windows_core::HRESULT(0x800704c7u32 as i32)),
                ))),
                "wait" => installer_response(Err(InstallerError::Wait(std::io::Error::other(
                    "native wait failure",
                )))),
                _ => unreachable!(),
            }
        }
    }
}
fn main() {
    let mode = std::env::args().nth(2).unwrap();
    let mut value = production::expose::outcome(&mode);
    for (name, prefix) in [
        ("launch", "Failed to start installer: "),
        ("wait", "Installer failed: "),
    ] {
        if mode == name {
            if let Some(error) = value["error"].as_str() {
                if error.starts_with(prefix) {
                    value["error"] = serde_json::json!(format!("{prefix}<OS_ERROR>"));
                }
            }
        }
    }
    println!("{}", value);
}
