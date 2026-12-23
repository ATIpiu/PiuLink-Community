use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::CommandProposal;

pub const MAX_COMMAND_BYTES: usize = 512;
pub const MAX_OUTPUT_BYTES: usize = 4096;
const MAX_STREAM_CAPTURE_BYTES: usize = 256 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
const READER_JOIN_GRACE_NORMAL: Duration = Duration::from_secs(2);
const READER_JOIN_GRACE_TIMEOUT: Duration = Duration::from_millis(500);

/// 严格校验单行排障命令：拒绝空命令、超长、CR/LF、控制字符、ANSI 转义与危险 shell 注入语法。
pub fn validate_single_line_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() {
        return Err("command must not be empty");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err("command exceeds 512 bytes");
    }
    if command.contains('\r') || command.contains('\n') {
        return Err("command must be single-line");
    }
    if command.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("command must not contain control characters");
    }
    if command.contains("\u{1b}[") {
        return Err("command must not contain ANSI escape sequences");
    }
    if command.contains(';') {
        return Err("command must not contain command separator ';'");
    }
    if command.contains("$(") {
        return Err("command must not contain subexpression '$('");
    }
    if command.contains('`') {
        return Err("command must not contain backtick escape");
    }
    if command.contains('|') {
        return Err("command must not contain pipe operator '|'");
    }
    if command.contains('&') {
        return Err("command must not contain operator '&'");
    }
    if command.contains('>') {
        return Err("command must not contain redirection operator '>'");
    }
    let lower = command.to_ascii_lowercase();
    for token in lower.split(|c: char| {
        c.is_ascii_whitespace() || matches!(c, '(' | ')' | '"' | '\'' | '|' | '&' | '>')
    }) {
        if let Some(flag) = token.strip_prefix('-') {
            if matches!(flag, "e" | "ec" | "en")
                || (flag.len() >= 3 && "encodedcommand".starts_with(flag))
            {
                return Err("command must not use encoded PowerShell arguments");
            }
        }
        if token == "iex" || token == "invoke-expression" {
            return Err("command must not invoke dynamic expression evaluation");
        }
    }
    Ok(())
}

/// 校验完整的命令建议（单行校验 + 必须有中文/非空说明）。
pub fn validate_command_proposal(proposal: &CommandProposal) -> Result<(), &'static str> {
    validate_single_line_command(&proposal.cmd)?;
    if proposal.explanation.trim().is_empty() {
        return Err("command explanation must not be empty");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandExecutionResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub sanitized_output: String,
}

fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured);
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut guard) = captured_clone.lock() {
                        if guard.len() < max_bytes {
                            let take = n.min(max_bytes - guard.len());
                            guard.extend_from_slice(&buf[..take]);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = done_tx.send(());
    });
    (captured, done_rx)
}

fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// 在用户明确点击确认/回车后，于用户本机执行已校验的单行 PowerShell 命令。
/// 输出会立即脱敏并截断至 MAX_OUTPUT_BYTES。
pub fn execute_confirmed_command(command: &str) -> Result<CommandExecutionResult, String> {
    execute_confirmed_command_with_timeout(command, COMMAND_TIMEOUT)
}

fn execute_confirmed_command_with_timeout(
    command: &str,
    timeout: Duration,
) -> Result<CommandExecutionResult, String> {
    validate_single_line_command(command).map_err(|e| format!("命令校验未通过：{e}"))?;

    let mut child = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            command,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动本机 PowerShell 失败：{e}"))?;

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "无法接管 PowerShell 标准输出管道".to_string())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "无法接管 PowerShell 标准错误管道".to_string())?;

    let (stdout_buf, stdout_done) =
        spawn_bounded_pipe_reader(stdout_pipe, MAX_STREAM_CAPTURE_BYTES);
    let (stderr_buf, stderr_done) =
        spawn_bounded_pipe_reader(stderr_pipe, MAX_STREAM_CAPTURE_BYTES);

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    kill_process_tree(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待命令执行失败：{e}"));
            }
        }
    };

    let grace = if timed_out {
        READER_JOIN_GRACE_TIMEOUT
    } else {
        READER_JOIN_GRACE_NORMAL
    };
    let drain_deadline = Instant::now() + grace;
    let _ = stdout_done.recv_timeout(drain_deadline.saturating_duration_since(Instant::now()));
    let _ = stderr_done.recv_timeout(drain_deadline.saturating_duration_since(Instant::now()));

    let stdout_bytes = stdout_buf.lock().map(|g| g.clone()).unwrap_or_default();
    let stderr_bytes = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();

    let mut combined = String::new();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    if !stdout.trim().is_empty() {
        combined.push_str(stdout.trim_end());
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push_str("\n[stderr]\n");
        }
        combined.push_str(stderr.trim_end());
    }
    if timed_out {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&format!(
            "[执行超时：超过 {} 秒已自动中止]",
            timeout.as_secs().max(1)
        ));
    }
    if combined.trim().is_empty() {
        combined.push_str("(命令已执行，无标准输出)");
    }

    let exit_code = status
        .and_then(|s| s.code())
        .unwrap_or(if timed_out { -1 } else { 1 });
    Ok(CommandExecutionResult {
        exit_code,
        timed_out,
        sanitized_output: sanitize_and_truncate_output(&combined, MAX_OUTPUT_BYTES),
    })
}

/// 脱敏输出（用户名路径、密钥/Token 字段、公网 IPv4）并智能截断（优先保留错误行 + 末尾）。
pub fn sanitize_and_truncate_output(raw: &str, max_bytes: usize) -> String {
    let mut text = strip_ansi_sequences(raw);
    text = redact_windows_user_paths(&text);
    text = redact_secrets(&text);
    text = redact_public_ipv4(&text);
    truncate_keeping_priority_lines(&text, max_bytes)
}

fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn redact_windows_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &input[i..];
        let lower_prefix = rest.get(..8).map(|s| s.to_ascii_lowercase());
        if matches!(lower_prefix.as_deref(), Some(":\\users\\") | Some(":/users/")) && i >= 1 {
            // Append `:\Users\`
            out.push_str(&rest[..8]);
            i += 8;
            let sep = bytes[i - 1] as char;
            // Skip username segment until next separator or whitespace
            let start = i;
            while i < bytes.len() {
                let b = bytes[i];
                if b == b'\\' || b == b'/' || b.is_ascii_whitespace() || b == b'"' || b == b'\'' {
                    break;
                }
                i += 1;
            }
            if i > start {
                out.push_str("<USER>");
            } else {
                let _ = sep;
            }
            continue;
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_secrets(input: &str) -> String {
    let mut result_lines = Vec::new();
    for line in input.lines() {
        let mut s = line.to_string();
        for prefix in ["sk-", "ghp_", "gho_", "AKIA", "Bearer "] {
            s = redact_prefixed_token(&s, prefix);
        }
        for key in ["password=", "password:", "token=", "token:", "secret=", "api_key=", "apikey="] {
            let mut search_from = 0;
            while search_from < s.len() {
                if !s.is_char_boundary(search_from) {
                    break;
                }
                let lower = s[search_from..].to_ascii_lowercase();
                let Some(rel_pos) = lower.find(key) else {
                    break;
                };
                let pos = search_from + rel_pos;
                let val_start = pos + key.len();
                if val_start > s.len() || !s.is_char_boundary(val_start) {
                    break;
                }
                let mut val_end = val_start;
                let rest_bytes = s.as_bytes();
                while val_end < rest_bytes.len() && rest_bytes[val_end].is_ascii_whitespace() {
                    val_end += 1;
                }
                let tok_start = val_end;
                while val_end < rest_bytes.len()
                    && !rest_bytes[val_end].is_ascii_whitespace()
                    && rest_bytes[val_end] != b','
                    && rest_bytes[val_end] != b';'
                    && rest_bytes[val_end] != b'"'
                {
                    val_end += 1;
                }
                if val_end > tok_start
                    && s.is_char_boundary(tok_start)
                    && s.is_char_boundary(val_end)
                {
                    s.replace_range(tok_start..val_end, "<REDACTED>");
                    search_from = tok_start + "<REDACTED>".len();
                } else {
                    search_from = val_start;
                }
            }
        }
        result_lines.push(s);
    }
    result_lines.join("\n")
}

fn redact_prefixed_token(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + prefix.len()..];
        let tok_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.')
            .count();
        if tok_len >= 8 {
            if prefix == "Bearer " {
                out.push_str("Bearer <REDACTED>");
            } else {
                out.push_str("<REDACTED>");
            }
            rest = &after[tok_len..];
        } else {
            out.push_str(prefix);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn redact_public_ipv4(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let token = &input[start..i];
            if let Some(masked) = maybe_mask_public_ip(token) {
                out.push_str(&masked);
            } else {
                out.push_str(token);
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn maybe_mask_public_ip(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let octets: Vec<u8> = parts.iter().filter_map(|p| p.parse::<u8>().ok()).collect();
    if octets.len() != 4 {
        return None;
    }
    let [a, b, _, _] = [octets[0], octets[1], octets[2], octets[3]];
    let is_private_or_local = a == 10
        || a == 127
        || a == 0
        || (a == 192 && b == 168)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 169 && b == 254)
        || (a == 100 && (64..=127).contains(&b));
    if is_private_or_local {
        None
    } else {
        Some(format!("{a}.{b}.x.x"))
    }
}

fn truncate_keeping_priority_lines(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let lines: Vec<&str> = input.lines().collect();
    let mut priority: Vec<&str> = Vec::new();
    for line in &lines {
        let lower = line.to_ascii_lowercase();
        if lower.contains("error")
            || lower.contains("warn")
            || lower.contains("fail")
            || line.contains("失败")
            || line.contains("异常")
            || lower.contains("exception")
            || lower.contains("denied")
        {
            priority.push(line);
        }
    }

    let mut out = String::new();
    if !priority.is_empty() {
        out.push_str("[关键错误/告警行]\n");
        let budget = max_bytes / 2;
        for line in priority {
            if out.len() + line.len() + 1 > budget {
                break;
            }
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("[输出末尾]\n");
    }

    let remaining = max_bytes.saturating_sub(out.len() + 24);
    let mut tail_start = input.len().saturating_sub(remaining);
    while tail_start < input.len() && !input.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if tail_start > 0 {
        out.push_str("...[已截断]...\n");
    }
    out.push_str(&input[tail_start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_single_line_commands() {
        assert!(validate_single_line_command("piulink-host.exe status").is_ok());
        assert!(validate_single_line_command("Get-Content log.txt -Encoding UTF8").is_ok());
        assert!(validate_single_line_command("").is_err());
        assert!(validate_single_line_command("echo 1\necho 2").is_err());
        assert!(validate_single_line_command("echo 1\r").is_err());
        assert!(validate_single_line_command("whoami\x03").is_err());
        assert!(validate_single_line_command("echo \x1b[31mred").is_err());
        assert!(validate_single_line_command(&"a".repeat(513)).is_err());
    }

    #[test]
    fn rejects_shell_injection_and_encoded_powershell_commands() {
        assert!(validate_single_line_command("Get-Service; calc").is_err());
        assert!(validate_single_line_command("echo $(whoami)").is_err());
        assert!(validate_single_line_command("echo `whoami`").is_err());
        assert!(validate_single_line_command("powershell -enc ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("powershell -ec ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("powershell -e ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("powershell -en ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("powershell -EncodedCommand ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("Get-Service | Out-File x.txt").is_err());
        assert!(validate_single_line_command("cmd /c echo ok & calc").is_err());
        assert!(validate_single_line_command("echo secret > out.txt").is_err());
        assert!(validate_single_line_command("iex 'whoami'").is_err());
        assert!(validate_single_line_command("Get-Content x | IEX").is_err());
        assert!(validate_single_line_command("Invoke-Expression 'whoami'").is_err());
    }

    #[test]
    fn sanitizes_paths_tokens_and_public_ips() {
        let raw = r#"User path C:\Users\Alice\AppData\Local\PiuLink
Bearer eyJhbGciOiJIUzI1NiJ9.abcdef
token=supersecrettoken123
sk-1234567890abcdef1234
LAN 192.168.1.30 and loopback 127.0.0.1 and WAN 47.93.41.226"#;
        let clean = sanitize_and_truncate_output(raw, 4096);
        assert!(clean.contains(r"C:\Users\<USER>\AppData"));
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!clean.contains("supersecrettoken123"));
        assert!(!clean.contains("sk-1234567890"));
        assert!(clean.contains("192.168.1.30"));
        assert!(clean.contains("127.0.0.1"));
        assert!(clean.contains("47.93.x.x"));
        assert!(!clean.contains("47.93.41.226"));
    }

    #[test]
    fn truncates_preserving_error_lines() {
        let mut big = String::new();
        big.push_str("ERROR: port 48989 bind failed\n");
        for i in 0..300 {
            big.push_str(&format!("info line number {i} padding padding padding\n"));
        }
        let res = sanitize_and_truncate_output(&big, 512);
        assert!(res.len() <= 560);
        assert!(res.contains("ERROR: port 48989 bind failed"));
    }

    #[test]
    fn redact_secrets_handles_multibyte_utf8_and_multiple_keys_without_panicking() {
        let raw = "认证失败 password=very_long_secret_value_12345 中文日志 token=abc123; 密钥 secret=中文秘密 值";
        let clean = sanitize_and_truncate_output(raw, 4096);
        assert!(clean.contains("认证失败"));
        assert!(clean.contains("中文日志"));
        assert!(!clean.contains("very_long_secret_value_12345"));
        assert!(!clean.contains("abc123"));
        assert!(!clean.contains("中文秘密"));
        assert!(clean.contains("password=<REDACTED>"));
        assert!(clean.contains("token=<REDACTED>"));
        assert!(clean.contains("secret=<REDACTED>"));
        assert!(clean.contains("值"));
    }

    #[test]
    fn large_output_over_32kb_completes_without_pipe_deadlock() {
        let started = Instant::now();
        let res = execute_confirmed_command_with_timeout(
            "Write-Output ('A' * 49152)",
            Duration::from_secs(10),
        )
        .expect("large output command should succeed");
        assert!(!res.timed_out, "command should not time out on >32KB output");
        assert_eq!(res.exit_code, 0);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "command took too long: {:?}",
            started.elapsed()
        );
        assert!(res.sanitized_output.contains("AAAA"));
        assert!(res.sanitized_output.len() <= MAX_OUTPUT_BYTES + 64);
    }

    #[test]
    fn slow_command_hits_timeout_cleanly() {
        let started = Instant::now();
        let res = execute_confirmed_command_with_timeout(
            "Start-Sleep -Seconds 15",
            Duration::from_secs(2),
        )
        .expect("timeout should return Ok(CommandExecutionResult)");
        assert!(res.timed_out, "slow command must report timed_out=true");
        assert_eq!(res.exit_code, -1);
        assert!(res.sanitized_output.contains("执行超时"));
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "timeout cleanup took too long: {:?}",
            started.elapsed()
        );
    }
}
