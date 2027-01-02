use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{
    AiBackendInfo, AiBackendKind, CcSwitchMode, LocalCliTool, DEFAULT_OFFICIAL_ASSIST_URL,
};

const LOCAL_SERVICE_CANDIDATES: &[(&str, &str)] = &[
    ("本机 Basalt", "http://127.0.0.1:8090"),
    ("本机 Ollama", "http://127.0.0.1:11434"),
    ("本机 LM Studio", "http://127.0.0.1:1234"),
    ("本机 vLLM / OpenAI", "http://127.0.0.1:8000"),
    ("本机 llama.cpp", "http://127.0.0.1:8080"),
];

const CLI_CANDIDATES: &[LocalCliTool] = &[
    LocalCliTool::Codex,
    LocalCliTool::ClaudeCode,
    LocalCliTool::Antigravity,
    LocalCliTool::Pi,
    LocalCliTool::Gemini,
    LocalCliTool::DeepSeekHarness,
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProbeReport {
    pub cc_switch_detected: bool,
    pub cc_switch_apps: HashMap<String, CcSwitchMode>,
    pub backends: Vec<AiBackendInfo>,
}

/// 只读结构：严禁反序列化 `contract.key` 等任何敏感字段。
#[derive(Deserialize)]
struct CcSwitchLiveState {
    #[serde(default)]
    apps: HashMap<String, CcSwitchAppEntry>,
}

#[derive(Deserialize)]
struct CcSwitchAppEntry {
    #[serde(default)]
    mode: String,
}

#[derive(Deserialize)]
struct OpenAiModelsResp {
    #[serde(default)]
    data: Vec<OpenAiModelItem>,
}

#[derive(Deserialize)]
struct OpenAiModelItem {
    #[serde(default)]
    id: String,
}

/// 只读探测本机已授权 CLI、CC-Switch 托管状态、本机 OpenAI 兼容服务及官方兜底。
/// 全程不读取或上传任何云端 API Key。
pub fn probe_local_backends() -> ProbeReport {
    let user_home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let cc_switch_apps = user_home
        .as_deref()
        .map(read_cc_switch_modes)
        .unwrap_or_default();
    let cc_switch_detected = !cc_switch_apps.is_empty();

    let search_dirs = build_cli_search_dirs(user_home.as_deref());
    let mut backends = Vec::new();

    // 1. 本机已授权 CLI（首选，数据不出本机）
    for &tool in CLI_CANDIDATES {
        if let Some(exe) = find_cli_in_dirs(tool.command_names(), &search_dirs) {
            let cc_mode = tool
                .cc_switch_key()
                .and_then(|k| cc_switch_apps.get(k).cloned());
            let label = match &cc_mode {
                Some(mode) => format!("{} ({})", tool.display_name(), mode.badge_label()),
                None => tool.display_name().to_string(),
            };
            let subtitle = format!("本地 CLI · {}", exe.display());
            backends.push(AiBackendInfo {
                id: format!("cli:{tool:?}").to_ascii_lowercase(),
                label,
                subtitle,
                local_only: true,
                kind: AiBackendKind::LocalCli {
                    cli: tool,
                    executable: exe,
                    cc_switch: cc_mode,
                },
            });
        }
    }

    // 2. 本机 127.0.0.1 OpenAI 兼容服务（500ms 超时）
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(500)))
        .build()
        .into();
    for &(name, base_url) in LOCAL_SERVICE_CANDIDATES {
        if let Some(model) = probe_local_openai_service(&agent, base_url) {
            backends.push(AiBackendInfo {
                id: format!("local_openai:{base_url}"),
                label: format!("{name} ({model})"),
                subtitle: format!("本机服务 · {base_url}"),
                local_only: true,
                kind: AiBackendKind::LocalOpenAi {
                    service_name: name.to_string(),
                    base_url: base_url.to_string(),
                    model,
                },
            });
        }
    }

    // 3. 官方免配置兜底（始终可用）
    let official_url = std::env::var("PIULINK_AI_ASSIST_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OFFICIAL_ASSIST_URL.to_string());
    backends.push(AiBackendInfo {
        id: "official:fallback".to_string(),
        label: "PiuLink 官方 AI 助手（免配置兜底）".to_string(),
        subtitle: "仅上传脱敏诊断摘要与建议，不触碰本机密钥与终端".to_string(),
        local_only: false,
        kind: AiBackendKind::OfficialFallback {
            endpoint: official_url,
        },
    });

    ProbeReport {
        cc_switch_detected,
        cc_switch_apps,
        backends,
    }
}

pub fn read_cc_switch_modes(user_home: &Path) -> HashMap<String, CcSwitchMode> {
    let path = user_home.join(".cc-switch").join("live-state.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    parse_cc_switch_live_state(&raw)
}

pub fn parse_cc_switch_live_state(raw: &str) -> HashMap<String, CcSwitchMode> {
    let Ok(parsed) = serde_json::from_str::<CcSwitchLiveState>(raw) else {
        return HashMap::new();
    };
    let mut modes = HashMap::new();
    for (app, entry) in parsed.apps {
        let mode = match entry.mode.trim().to_ascii_lowercase().as_str() {
            "proxy" => CcSwitchMode::Proxy,
            "direct" => CcSwitchMode::Direct,
            _ => continue,
        };
        modes.insert(app.to_ascii_lowercase(), mode);
    }
    modes
}

fn build_cli_search_dirs(user_home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    if let Some(home) = user_home {
        for rel in [
            "bin",
            r".local\bin",
            r".local\pi-agent",
            r".cargo\bin",
            r"AppData\Roaming\npm",
        ] {
            let p = home.join(rel);
            if p.is_dir() && !dirs.iter().any(|d| d == &p) {
                dirs.push(p);
            }
        }
    }
    dirs
}

fn find_cli_in_dirs(names: &[&str], dirs: &[PathBuf]) -> Option<PathBuf> {
    // Windows npm also installs extensionless POSIX shell shims.
    const EXTS: &[&str] = &[".exe"];
    for dir in dirs {
        for name in names {
            for ext in EXTS {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn probe_local_openai_service(agent: &ureq::Agent, base_url: &str) -> Option<String> {
    let url = format!("{}/v1/models", base_url.trim_end_matches('/'));
    let mut resp = agent.get(&url).call().ok()?;
    let body = resp.body_mut().read_to_string().ok()?;
    let parsed: OpenAiModelsResp = serde_json::from_str(&body).ok()?;
    let first = parsed
        .data
        .into_iter()
        .map(|m| m.id.trim().to_string())
        .find(|id| !id.is_empty())
        .unwrap_or_else(|| "default".to_string());
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_posix_shims_in_windows_tool_search() {
        let temp = std::env::temp_dir().join(format!("piulink-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp).unwrap();
        std::fs::write(temp.join("tool"), "#!/bin/sh").unwrap();
        assert!(find_cli_in_dirs(&["tool"], std::slice::from_ref(&temp)).is_none());
        std::fs::write(temp.join("tool.exe"), b"MZ").unwrap();
        assert_eq!(find_cli_in_dirs(&["tool"], std::slice::from_ref(&temp)), Some(temp.join("tool.exe")));
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn parses_cc_switch_modes_without_touching_secrets() {
        let json = r#"{
            "version": 1,
            "apps": {
                "claude": {
                    "mode": "proxy",
                    "attached": true,
                    "contract": { "version": 1, "key": "secret-must-be-ignored" }
                },
                "codex": { "mode": "direct" },
                "gemini": { "mode": "direct" }
            }
        }"#;
        let modes = parse_cc_switch_live_state(json);
        assert_eq!(modes.get("claude"), Some(&CcSwitchMode::Proxy));
        assert_eq!(modes.get("codex"), Some(&CcSwitchMode::Direct));
        assert_eq!(modes.get("gemini"), Some(&CcSwitchMode::Direct));
    }

    #[test]
    fn always_includes_official_fallback_backend() {
        let report = probe_local_backends();
        assert!(report
            .backends
            .iter()
            .any(|b| matches!(b.kind, AiBackendKind::OfficialFallback { .. })));
    }
}
