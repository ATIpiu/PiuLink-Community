pub mod probe;
pub mod runner;
pub mod security;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub use probe::{probe_local_backends, ProbeReport};
pub use runner::{parse_assist_response, run_assist_turn, DEFAULT_OFFICIAL_ASSIST_URL};
pub use security::{
    execute_confirmed_command, sanitize_and_truncate_output, validate_single_line_command,
    CommandExecutionResult, MAX_OUTPUT_BYTES,
};

/// CC-Switch 托管模式（只读感知，绝不读取密钥）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CcSwitchMode {
    Proxy,
    Direct,
}

impl CcSwitchMode {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Proxy => "CC-Switch 代理",
            Self::Direct => "CC-Switch 直连",
        }
    }
}

/// 支持的本地/兜底 AI 后端类型。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiBackendKind {
    LocalCli {
        cli: LocalCliTool,
        executable: PathBuf,
        cc_switch: Option<CcSwitchMode>,
    },
    LocalOpenAi {
        service_name: String,
        base_url: String,
        model: String,
    },
    OfficialFallback {
        endpoint: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalCliTool {
    Codex,
    ClaudeCode,
    Antigravity,
    Pi,
    Gemini,
    DeepSeekHarness,
}

impl LocalCliTool {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Codex => "本机 Codex",
            Self::ClaudeCode => "本机 Claude Code",
            Self::Antigravity => "本机 Antigravity (agy)",
            Self::Pi => "本机 Pi Agent",
            Self::Gemini => "本机 Gemini CLI",
            Self::DeepSeekHarness => "本机 DeepSeek Harness",
        }
    }

    pub fn command_names(&self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["codex"],
            Self::ClaudeCode => &["claude"],
            Self::Antigravity => &["agy"],
            Self::Pi => &["pi"],
            Self::Gemini => &["gemini"],
            Self::DeepSeekHarness => &["dsh"],
        }
    }

    pub fn cc_switch_key(&self) -> Option<&'static str> {
        match self {
            Self::Codex => Some("codex"),
            Self::ClaudeCode => Some("claude"),
            Self::Gemini => Some("gemini"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiBackendInfo {
    pub id: String,
    pub label: String,
    pub subtitle: String,
    pub local_only: bool,
    pub kind: AiBackendKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandRisk {
    ReadOnly,
    Service,
    Config,
}

impl CommandRisk {
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReadOnly => "只读检测",
            Self::Service => "服务操作",
            Self::Config => "修改配置",
        }
    }

    pub fn css_class(&self) -> &'static str {
        match self {
            Self::ReadOnly => "is-safe",
            Self::Service => "is-warn",
            Self::Config => "is-danger",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_only" | "readonly" | "read" | "inspect" => Some(Self::ReadOnly),
            "service" | "restart" => Some(Self::Service),
            "config" | "modify" => Some(Self::Config),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandProposal {
    pub cmd: String,
    pub explanation: String,
    pub risk: CommandRisk,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistTurnResponse {
    pub reply: String,
    pub command: Option<CommandProposal>,
    pub needs_human: bool,
    pub quick_replies: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistRole {
    User,
    Assistant,
    CommandOutput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandCardState {
    Pending,
    Running,
    Executed,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistMessage {
    pub id: u64,
    pub role: AssistRole,
    pub text: String,
    pub command: Option<CommandProposal>,
    pub command_state: CommandCardState,
    pub needs_human: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LocalContextSnapshot {
    pub client_version: String,
    pub host_installed: bool,
    pub host_ready: bool,
    pub host_status_summary: String,
    pub selected_device_name: String,
    pub recent_error: String,
    pub active_stream_count: usize,
    pub recent_logs_excerpt: String,
}
