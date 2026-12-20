//! Installer artifact hash & Authenticode verification.
//! `verify_authenticode` matches the `rust-anything` gate-verified `install-rs` port.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Returns the anchored system Windows PowerShell executable path.
pub(crate) fn system_powershell_exe() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthenticodeVerificationResult {
    pub is_valid: bool,
    pub signer_subject: Option<String>,
    pub signer_thumbprint: Option<String>,
    pub message: String,
}

/// Verifies a file's Windows Authenticode signature against expected subject and thumbprint.
pub fn verify_authenticode(
    file_path: &str,
    expected_subject: &str,
    expected_thumbprint: &str,
) -> AuthenticodeVerificationResult {
    if !cfg!(windows) {
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: None,
            signer_thumbprint: None,
            message: "Authenticode verification requires Windows.".to_string(),
        };
    }

    if file_path.is_empty() || file_path.contains('\0') || !Path::new(file_path).is_file() {
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: None,
            signer_thumbprint: None,
            message: "The signed file does not exist.".to_string(),
        };
    }

    let script = r#"
# The desktop app may inherit a PowerShell 7 module search path. This
# Windows PowerShell process must use its own bundled Security module.
$env:PSModulePath = [System.IO.Path]::Combine($PSHOME, 'Modules')
$ErrorActionPreference = 'Stop'
$p = $env:PIULINK_VERIFY_PATH
$sig = Get-AuthenticodeSignature -LiteralPath $p
$obj = [PSCustomObject]@{
  Status = [string]$sig.Status
  Subject = if ($sig.SignerCertificate) { [string]$sig.SignerCertificate.Subject } else { $null }
  Thumbprint = if ($sig.SignerCertificate) { [string]$sig.SignerCertificate.Thumbprint } else { $null }
}
$obj | ConvertTo-Json -Compress
"#;
    let mut cmd = std::process::Command::new(system_powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("PIULINK_VERIFY_PATH", file_path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = match cmd.output() {
        Ok(output) => output,
        Err(err) => {
            return AuthenticodeVerificationResult {
                is_valid: false,
                signer_subject: None,
                signer_thumbprint: None,
                message: format!(
                    "Failed to launch Windows PowerShell for Authenticode verification: {err}"
                ),
            };
        }
    };

    if !output.status.success() {
        let code = output
            .status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet: String = stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no error output")
            .chars()
            .take(180)
            .collect();
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: None,
            signer_thumbprint: None,
            message: format!(
                "Authenticode verification tool exited with code {code}: {snippet}"
            ),
        };
    }

    let parsed: Value = match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(err) => {
            return AuthenticodeVerificationResult {
                is_valid: false,
                signer_subject: None,
                signer_thumbprint: None,
                message: format!(
                    "Authenticode verification returned unreadable output: {err}"
                ),
            };
        }
    };
    let status = parsed
        .get("Status")
        .and_then(Value::as_str)
        .unwrap_or("UnknownError");

    if status != "Valid" {
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: None,
            signer_thumbprint: None,
            message: format!(
                "Windows rejected the Authenticode signature (0x800B0100, status: {status})."
            ),
        };
    }

    let subject = parsed.get("Subject").and_then(Value::as_str);
    let thumbprint = parsed.get("Thumbprint").and_then(Value::as_str);

    let (Some(subject), Some(thumbprint)) = (subject, thumbprint) else {
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: None,
            signer_thumbprint: None,
            message: "Cannot find the requested object.".to_string(),
        };
    };

    if subject != expected_subject || !thumbprint.eq_ignore_ascii_case(expected_thumbprint) {
        return AuthenticodeVerificationResult {
            is_valid: false,
            signer_subject: Some(subject.to_string()),
            signer_thumbprint: Some(thumbprint.to_string()),
            message: "The payload is signed, but not by the reviewed Sunshine certificate."
                .to_string(),
        };
    }

    AuthenticodeVerificationResult {
        is_valid: true,
        signer_subject: Some(subject.to_string()),
        signer_thumbprint: Some(thumbprint.to_string()),
        message: "The Authenticode signature and signer identity are valid.".to_string(),
    }
}

/// Computes lowercase hex SHA-256 digest of a file.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Verifies a file's SHA-256 against an expected hex string (case-insensitive).
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> io::Result<bool> {
    let actual = sha256_file(path)?;
    Ok(actual.eq_ignore_ascii_case(expected_hex.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn verify_authenticode_validates_kernel32_and_rejects_injection() {
        let root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let kernel32 = root.join("System32").join("kernel32.dll");
        let kernel32_str = kernel32.to_string_lossy().to_string();

        // First probe with mismatched expected identity: Windows verifies the real signature
        // and reports the actual Microsoft signer subject & thumbprint.
        let probe = verify_authenticode(&kernel32_str, "CN=Wrong", "0000");
        assert!(!probe.is_valid);
        let subject = probe
            .signer_subject
            .expect("kernel32.dll should have a valid Windows Authenticode signer subject");
        let thumbprint = probe
            .signer_thumbprint
            .expect("kernel32.dll should have a valid Windows Authenticode thumbprint");
        assert!(!subject.is_empty());
        assert!(!thumbprint.is_empty());

        // Now verify with the real subject and thumbprint -> must succeed.
        let valid = verify_authenticode(&kernel32_str, &subject, &thumbprint);
        assert!(valid.is_valid, "expected valid signature: {}", valid.message);

        // Command injection attempt must be rejected cleanly without spawning anything.
        let injected = format!("{kernel32_str}; calc");
        let rej = verify_authenticode(&injected, &subject, &thumbprint);
        assert!(!rej.is_valid);
        assert_eq!(rej.message, "The signed file does not exist.");
    }
}
