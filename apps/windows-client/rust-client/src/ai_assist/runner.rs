use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::security::{sanitize_and_truncate_output, validate_command_proposal};
use super::{
    AiBackendInfo, AiBackendKind, AssistMessage, AssistRole, AssistTurnResponse, CommandProposal,
    CommandRisk, LocalCliTool, LocalContextSnapshot,
};

pub const DEFAULT_OFFICIAL_ASSIST_URL: &str = "https://blog.atipiu.org/piulink-support/api/v1/local-assist/turn";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CLI_TIMEOUT: Duration = Duration::from_secs(75);
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_CLI_PIPE_BYTES: usize = 2 * 1024 * 1024;

const SYSTEM_PROMPT: &str = r#"你是 PiuLink 内置在用户本机应用中的「AI 排障助手」。
你的职责：用清晰、简短的中文大白话帮用户定位和解决 PiuLink 远程桌面与串流问题。

【核心规则】
1. 命令执行 100% 在用户本机，由用户亲手点击确认才会执行；绝不要假装你已经执行了命令。
2. 每次只抓 1 个最核心的排查点，优先建议只读命令（risk="read_only"）。
3. Windows 真实常用只读诊断命令（白名单直连执行，不要使用管道、重定向或 PowerShell 组合脚本）：
   - 被控端只读 CLI：piulink-host.exe summary --json / check --json / doctor --json / displays --json / stream-log --json / logs --source all --level warn --json / vdev status --json / service status --json / status --json / port --json
   - 被控端恢复 CLI（须设 risk="service" 或 "config"）：piulink-host.exe repair-desktop --json / recover-windows --json / end-stream --json / service restart --json / vdev create-vdd --json / set-port <port|default>
   - 控制端只读 CLI：piulink bundle --with-local-host --json / doctor --json / routes --probe-all --json / prefs show --json / diagnose --json / qos-probe --json / hud-log --lines 20 --json / trace-log --lines 20 --json / tunnel --json / stream-stats --json / logs --lines 30 --json
   - 控制端追踪开关（须设 risk="config"）：piulink trace on --json / piulink trace off --json / piulink trace clear --json
   - 端口监听检查：netstat -ano
   - 服务状态检查：sc query PiuLinkRustStream
4. 回复中不要暴露源码文件名、行号或内部函数名。
5. 必须只输出一个合法 JSON 对象（不要加多余解释），字段如下：
{
  "reply": "给用户的中文诊断说明与下一步建议",
  "command": {
    "cmd": "单行 PowerShell 命令（不需要执行命令时省略或填 null）",
    "explanation": "中文说明这条命令做什么、为什么需要跑",
    "risk": "read_only | service | config"
  },
  "needs_human": false,
  "quick_replies": ["可选的 2-3 个快捷反馈按钮文案"]
}"#;

#[derive(Deserialize)]
struct RawAssistResponse {
    #[serde(default)]
    reply: String,
    #[serde(default)]
    command: Option<RawCommandProposal>,
    #[serde(default)]
    needs_human: bool,
    #[serde(default)]
    quick_replies: Vec<String>,
}

#[derive(Deserialize)]
struct RawCommandProposal {
    #[serde(default)]
    cmd: String,
    #[serde(default)]
    explanation: String,
    #[serde(default)]
    risk: String,
}

#[derive(Serialize)]
struct OfficialTurnRequest<'a> {
    client_version: &'a str,
    local_context: &'a LocalContextSnapshot,
    messages: Vec<OfficialTurnMsg<'a>>,
}

#[derive(Serialize)]
struct OfficialTurnMsg<'a> {
    role: &'a str,
    text: String,
}

/// 调用用户选择的后端（本机 CLI / 本机 OpenAI 服务 / 官方无状态兜底）执行一轮诊断。
pub fn run_assist_turn(
    backend: &AiBackendInfo,
    history: &[AssistMessage],
    context: &LocalContextSnapshot,
) -> Result<AssistTurnResponse, String> {
    match &backend.kind {
        AiBackendKind::LocalCli { cli, executable, .. } => {
            let prompt = build_flat_prompt(history, context);
            let raw = invoke_local_cli(*cli, executable, &prompt)?;
            Ok(parse_assist_response(&raw))
        }
        AiBackendKind::LocalOpenAi { base_url, model, .. } => {
            let raw = invoke_local_openai(base_url, model, history, context)?;
            Ok(parse_assist_response(&raw))
        }
        AiBackendKind::OfficialFallback { endpoint } => {
            invoke_official_fallback(endpoint, history, context)
        }
    }
}

fn build_context_summary(ctx: &LocalContextSnapshot) -> String {
    let mut lines = vec![
        format!("客户端版本: {}", ctx.client_version),
        format!(
            "本机被控端: installed={}, ready={}, summary={}",
            ctx.host_installed, ctx.host_ready, ctx.host_status_summary
        ),
        format!("活动串流数: {}", ctx.active_stream_count),
    ];
    if !ctx.selected_device_name.trim().is_empty() {
        lines.push(format!("当前选中设备: {}", ctx.selected_device_name.trim()));
    }
    if !ctx.recent_error.trim().is_empty() {
        lines.push(format!(
            "最近界面报错: {}",
            sanitize_and_truncate_output(&ctx.recent_error, 512)
        ));
    }
    if !ctx.recent_logs_excerpt.trim().is_empty() {
        lines.push(format!(
            "本机日志摘录:\n{}",
            sanitize_and_truncate_output(&ctx.recent_logs_excerpt, 1500)
        ));
    }
    lines.join("\n")
}

fn build_flat_prompt(history: &[AssistMessage], context: &LocalContextSnapshot) -> String {
    let mut buf = String::new();
    buf.push_str(SYSTEM_PROMPT);
    buf.push_str("\n\n【本机实时状态】\n");
    buf.push_str(&build_context_summary(context));
    buf.push_str("\n\n【对话记录】\n");
    for msg in history.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
        let tag = match msg.role {
            AssistRole::User => "用户",
            AssistRole::Assistant => "助手",
            AssistRole::CommandOutput => "用户本机命令输出（已脱敏）",
        };
        buf.push_str(&format!("[{tag}]: {}\n", msg.text));
    }
    buf.push_str("\n请直接输出符合上述字段要求的单个 JSON 对象：");
    buf
}

fn has_shell_metacharacter(text: &str) -> bool {
    text.bytes().any(|b| b < 0x20 || b == 0x7f)
        || text
            .chars()
            .any(|c| matches!(c, '&' | '|' | '%' | '^' | '<' | '>' | ';' | '`' | '$'))
}

fn build_cli_command(executable: &Path, args: &[&str]) -> Result<Command, String> {
    if !executable.is_file() {
        return Err("本地 AI CLI 可执行文件不存在".to_string());
    }
    let exe_str = executable.to_string_lossy();
    if has_shell_metacharacter(&exe_str) {
        return Err("本地 AI CLI 路径包含不安全字符".to_string());
    }
    let ext = executable
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "exe" | "") {
        return Err(format!(
            "处于安全策略限制，已拒绝直接调用 .{ext} 脚本包装器（仅允许原生可执行文件）"
        ));
    }
    for &arg in args {
        if has_shell_metacharacter(arg) {
            return Err("本地 AI CLI 参数包含不安全元字符".to_string());
        }
    }
    let mut cmd = Command::new(executable);
    cmd.args(args);
    cmd.creation_flags(CREATE_NO_WINDOW);
    Ok(cmd)
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    reader: Option<R>,
    limit: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let Some(mut reader) = reader else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < limit {
                        let take = (limit - buf.len()).min(n);
                        buf.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
        buf
    })
}

fn invoke_local_cli(tool: LocalCliTool, executable: &Path, prompt: &str) -> Result<String, String> {
    let (args, use_stdin): (&[&str], bool) = match tool {
        LocalCliTool::Codex => (&["exec", "--skip-git-repo-check", "-"], true),
        LocalCliTool::ClaudeCode => (&["-p", "--output-format", "text"], true),
        LocalCliTool::Antigravity => (&["-p"], true),
        LocalCliTool::Pi => (&["-p", "--no-session"], true),
        LocalCliTool::Gemini => (&["-p", "请根据标准输入中的上下文完成排障并输出 JSON"], true),
        LocalCliTool::DeepSeekHarness => (&["-p"], true),
    };

    let mut cmd = build_cli_command(executable, args)?;
    cmd.stdin(if use_stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 {} 失败：{e}", tool.display_name()))?;

    let stdout_handle = spawn_bounded_reader(child.stdout.take(), MAX_CLI_PIPE_BYTES);
    let stderr_handle = spawn_bounded_reader(child.stderr.take(), MAX_CLI_PIPE_BYTES);

    if use_stdin {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt.as_bytes());
        }
    }

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= CLI_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{} 响应超时（>{}秒），可切换其他后端重试",
                        tool.display_name(),
                        CLI_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 {} 失败：{e}", tool.display_name()));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();

    if !status.success() && stdout.is_empty() {
        let detail = if stderr.is_empty() {
            format!("退出码 {:?}", status.code())
        } else {
            sanitize_and_truncate_output(&stderr, 400)
        };
        return Err(format!("{} 执行失败：{detail}", tool.display_name()));
    }

    if stdout.is_empty() {
        return Err(format!("{} 返回了空内容", tool.display_name()));
    }

    Ok(stdout)
}

fn invoke_local_openai(
    base_url: &str,
    model: &str,
    history: &[AssistMessage],
    context: &LocalContextSnapshot,
) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .into();

    let mut messages = vec![json!({
        "role": "system",
        "content": format!("{SYSTEM_PROMPT}\n\n【本机实时状态】\n{}", build_context_summary(context))
    })];
    for msg in history.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
        let role = match msg.role {
            AssistRole::User | AssistRole::CommandOutput => "user",
            AssistRole::Assistant => "assistant",
        };
        let content = if msg.role == AssistRole::CommandOutput {
            format!("[用户本机命令输出（已脱敏）]\n{}", msg.text)
        } else {
            msg.text.clone()
        };
        messages.push(json!({ "role": role, "content": content }));
    }

    let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
    let payload = json!({
        "model": model,
        "temperature": 0.2,
        "messages": messages,
    });

    let mut resp = agent
        .post(&url)
        .send_json(&payload)
        .map_err(|e| format!("请求本机服务 {base_url} 失败：{e}"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取本机服务响应失败：{e}"))?;

    let val: Value = serde_json::from_str(&body)
        .map_err(|e| format!("解析本机服务 JSON 失败：{e}"))?;
    val.pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "本机服务未返回有效的 message.content".to_string())
}

fn invoke_official_fallback(
    endpoint: &str,
    history: &[AssistMessage],
    context: &LocalContextSnapshot,
) -> Result<AssistTurnResponse, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .into();

    let sanitized_ctx = LocalContextSnapshot {
        client_version: context.client_version.clone(),
        host_installed: context.host_installed,
        host_ready: context.host_ready,
        host_status_summary: sanitize_and_truncate_output(&context.host_status_summary, 400),
        // Real device labels may themselves contain names, addresses or invitation codes.
        selected_device_name: if context.selected_device_name.is_empty() {
            String::new()
        } else {
            "已选设备".to_string()
        },
        recent_error: sanitize_and_truncate_output(&context.recent_error, 400),
        active_stream_count: context.active_stream_count,
        recent_logs_excerpt: sanitize_and_truncate_output(&context.recent_logs_excerpt, 1500),
    };

    let recent: Vec<&AssistMessage> = history
        .iter()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let req = OfficialTurnRequest {
        client_version: &sanitized_ctx.client_version,
        local_context: &sanitized_ctx,
        messages: recent
            .iter()
            .map(|m| OfficialTurnMsg {
                role: match m.role {
                    AssistRole::User => "user",
                    AssistRole::Assistant => "assistant",
                    AssistRole::CommandOutput => "command_output",
                },
                text: sanitize_and_truncate_output(&m.text, 8192),
            })
            .collect(),
    };

    let mut resp = agent
        .post(endpoint)
        .send_json(&req)
        .map_err(|e| format!("连接 PiuLink 官方 AI 兜底接口失败（可先切换到本机已装 AI）：{e}"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取官方 AI 响应失败：{e}"))?;
    Ok(parse_assist_response(&body))
}

/// 强容错解析模型输出：自动剥离 Markdown 代码块、提取首个 JSON 对象，
/// 并强制执行安全边界校验（不合法的命令建议直接丢弃，仅保留文字回复）。
pub fn parse_assist_response(raw: &str) -> AssistTurnResponse {
    let trimmed = raw.trim();
    if let Some(json_slice) = extract_first_json_object(trimmed) {
        if let Ok(parsed) = serde_json::from_str::<RawAssistResponse>(json_slice) {
            let reply = if parsed.reply.trim().is_empty() {
                "已完成分析，请查看下方建议。".to_string()
            } else {
                parsed.reply.trim().to_string()
            };
            let command = parsed.command.and_then(|c| {
                let risk = CommandRisk::from_str_loose(&c.risk)?;
                let mut proposal = CommandProposal {
                    cmd: c.cmd.trim().to_string(),
                    explanation: c.explanation.trim().to_string(),
                    risk,
                };
                validate_command_proposal(&mut proposal).ok()?;
                Some(proposal)
            });
            let quick_replies = parsed
                .quick_replies
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s.len() <= 60)
                .take(4)
                .collect();
            return AssistTurnResponse {
                reply,
                command,
                needs_human: parsed.needs_human,
                quick_replies,
            };
        }
    }

    AssistTurnResponse {
        reply: if trimmed.is_empty() {
            "未收到有效回复，请重试或切换其他 AI 后端。".to_string()
        } else {
            trimmed.to_string()
        },
        command: None,
        needs_human: false,
        quick_replies: Vec::new(),
    }
}

fn extract_first_json_object(input: &str) -> Option<&str> {
    let start = input.find('{')?;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (offset, ch) in input[start..].char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&input[start..=start + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_json_and_validates_command() {
        let raw = r#"```json
{
  "reply": "先检查一下本机 48989 端口有没有正常监听。",
  "command": {
    "cmd": "netstat -ano",
    "explanation": "只读检查 48989 串流端口是否处于监听状态",
    "risk": "read_only"
  },
  "needs_human": false,
  "quick_replies": ["还是连不上", "已恢复"]
}
```"#;
        let resp = parse_assist_response(raw);
        assert!(resp.reply.contains("48989"));
        let cmd = resp.command.expect("valid command should be preserved");
        assert_eq!(cmd.risk, CommandRisk::ReadOnly);
        assert_eq!(resp.quick_replies.len(), 2);
    }

    #[test]
    fn drops_multiline_injection_command_but_keeps_reply() {
        let raw = r#"{
  "reply": "请先看服务状态",
  "command": {
    "cmd": "echo ok\nrm -rf /",
    "explanation": "bad",
    "risk": "read_only"
  }
}"#;
        let resp = parse_assist_response(raw);
        assert_eq!(resp.reply, "请先看服务状态");
        assert!(resp.command.is_none());
    }

    #[test]
    fn falls_back_to_plain_text_when_not_json() {
        let resp = parse_assist_response("请先确认电脑端 PiuLink 服务已启动。");
        assert_eq!(resp.reply, "请先确认电脑端 PiuLink 服务已启动。");
        assert!(resp.command.is_none());
    }

    #[test]
    fn build_cli_command_rejects_script_wrappers_and_metacharacters() {
        let dir = std::env::temp_dir().join(format!("piulink-cli-sec-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let bat = dir.join("codex.bat");
        let ps1 = dir.join("codex.ps1");
        let exe = dir.join("codex.exe");
        std::fs::write(&bat, b"@echo off\r\n").unwrap();
        std::fs::write(&ps1, b"Write-Output ok\n").unwrap();
        std::fs::write(&exe, b"MZ").unwrap();

        assert!(build_cli_command(&bat, &["-p"]).is_err());
        assert!(build_cli_command(&ps1, &["-p"]).is_err());
        assert!(build_cli_command(&exe, &["-p", "ok & calc"]).is_err());
        assert!(build_cli_command(&exe, &["-p", "%COMSPEC%"]).is_err());
        assert!(build_cli_command(&exe, &["-p", "safe-arg"]).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
