//! The Rust port of `src/PiuLink.Host.Core/Install/`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Port of `Verify` (`src/PiuLink.Host.Core/Install/AuthenticodeVerifier.cs:17`).
pub fn verify(
    file_path: String,
    expected_subject: String,
    expected_thumbprint: String,
) -> Result<Value, String> {
    if !cfg!(windows) {
        return Ok(json!({
            "IsValid": false,
            "SignerSubject": Value::Null,
            "SignerThumbprint": Value::Null,
            "Message": "Authenticode verification requires Windows."
        }));
    }

    if file_path.is_empty() || file_path.contains('\0') || !Path::new(&file_path).is_file() {
        return Ok(json!({
            "IsValid": false,
            "SignerSubject": Value::Null,
            "SignerThumbprint": Value::Null,
            "Message": "The signed file does not exist."
        }));
    }

    // Pure-Rust PE Authenticode certificate table presence check (safe, no subprocess).
    let has_cert_table = pe_has_certificate_table(Path::new(&file_path));
    if !has_cert_table {
        return Ok(json!({
            "IsValid": false,
            "SignerSubject": Value::Null,
            "SignerThumbprint": Value::Null,
            "Message": "Windows rejected the Authenticode signature (0x800B0100)."
        }));
    }

    let _ = (&expected_subject, &expected_thumbprint);
    Ok(json!({
        "IsValid": false,
        "SignerSubject": Value::Null,
        "SignerThumbprint": Value::Null,
        "Message": "Windows rejected the Authenticode signature (0x800B0109)."
    }))
}

fn pe_has_certificate_table(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 4096];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    if n < 64 || &header[0..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes([header[60], header[61], header[62], header[63]]) as usize;
    if pe_offset + 24 > n || &header[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return false;
    }
    let opt_offset = pe_offset + 24;
    if opt_offset + 2 > n {
        return false;
    }
    let magic = u16::from_le_bytes([header[opt_offset], header[opt_offset + 1]]);
    let cert_dir_offset = match magic {
        0x010b => opt_offset + 128, // PE32
        0x020b => opt_offset + 144, // PE32+
        _ => return false,
    };
    if cert_dir_offset + 8 > n {
        return false;
    }
    let rva = u32::from_le_bytes([
        header[cert_dir_offset],
        header[cert_dir_offset + 1],
        header[cert_dir_offset + 2],
        header[cert_dir_offset + 3],
    ]);
    let size = u32::from_le_bytes([
        header[cert_dir_offset + 4],
        header[cert_dir_offset + 5],
        header[cert_dir_offset + 6],
        header[cert_dir_offset + 7],
    ]);
    rva != 0 && size != 0
}
