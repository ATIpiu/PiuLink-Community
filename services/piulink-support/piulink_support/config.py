from __future__ import annotations

import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml


@dataclass(frozen=True)
class BotConfig:
    app_id_env: str = "QQ_APP_ID"
    secret_env: str = "QQ_APP_SECRET"
    sandbox: bool = False
    public_messages: bool = True

    def resolve_credentials(self) -> tuple[str, str]:
        app_id = os.environ.get(self.app_id_env, "").strip()
        secret = os.environ.get(self.secret_env, "").strip()
        return app_id, secret


@dataclass(frozen=True)
class AgyConfig:
    binary: str = "/home/atipiu-home/.local/bin/agy"
    model: str = "gemini-4-hydrogen"
    effort: str = "low"
    timeout_seconds: float = 90.0
    workspace: str = ""
    schema_path: str = ""
    diagnostics_path: str = ""
    max_concurrent: int = 3


@dataclass(frozen=True)
class ReplyConfig:
    ack_delay_seconds: float = 4.5
    ack_text: str = "🔍 正在为您分析排查中，请稍候..."
    chunk_size: int = 1350


@dataclass(frozen=True)
class SessionConfig:
    ttl_seconds: int = 21600
    max_turns: int = 20
    diag_cache_ttl_seconds: int = 86400


@dataclass(frozen=True)
class SecurityConfig:
    rate_limit_count: int = 8
    rate_limit_window_seconds: int = 60
    max_input_chars: int = 12000
    max_warnings_before_block: int = 3
    warning_decay_seconds: int = 86400
    block_duration_seconds: int = 900
    admin_openids: tuple[str, ...] = ()
    admin_bind_code_env: str = "PIULINK_ADMIN_BIND_CODE"
    admin_label: str = "1522760512"

    def resolve_admin_bind_code(self) -> str:
        return os.environ.get(self.admin_bind_code_env, "").strip()


@dataclass(frozen=True)
class DatabaseConfig:
    path: str = ""


@dataclass(frozen=True)
class LogServerConfig:
    endpoint: str = "https://47.93.41.226:8443/piulink/v1/diagnostics"
    timeout_seconds: float = 18.0
    max_payload_bytes: int = 16384
    read_token_env: str = "PIULINK_DIAGNOSTICS_READ_TOKEN"
    verify_tls: bool = True

    def resolve_read_token(self) -> str:
        return os.environ.get(self.read_token_env, "").strip()


@dataclass(frozen=True)
class CodeIndexConfig:
    path: str = ""
    max_results: int = 3
    max_chars: int = 950
    min_score: float = 4.5


@dataclass(frozen=True)
class AppConfig:
    bot: BotConfig = field(default_factory=BotConfig)
    agy: AgyConfig = field(default_factory=AgyConfig)
    reply: ReplyConfig = field(default_factory=ReplyConfig)
    session: SessionConfig = field(default_factory=SessionConfig)
    security: SecurityConfig = field(default_factory=SecurityConfig)
    database: DatabaseConfig = field(default_factory=DatabaseConfig)
    log_server: LogServerConfig = field(default_factory=LogServerConfig)
    code_index: CodeIndexConfig = field(default_factory=CodeIndexConfig)


def _as_dict(value: Any) -> dict[str, Any]:
    return value if isinstance(value, dict) else {}


def load_config(path: Path | str, *, base_dir: Path | None = None) -> AppConfig:
    config_path = Path(path)
    root = base_dir or config_path.resolve().parent
    with open(config_path, "r", encoding="utf-8") as f:
        raw = yaml.safe_load(f) or {}

    bot_raw = _as_dict(raw.get("bot"))
    intents_raw = _as_dict(bot_raw.get("intents"))
    agy_raw = _as_dict(raw.get("agy"))
    reply_raw = _as_dict(raw.get("reply"))
    sess_raw = _as_dict(raw.get("session"))
    sec_raw = _as_dict(raw.get("security"))
    db_raw = _as_dict(raw.get("database"))
    log_raw = _as_dict(raw.get("log_server"))
    code_raw = _as_dict(raw.get("code_index"))

    return AppConfig(
        bot=BotConfig(
            app_id_env=str(bot_raw.get("app_id_env", "QQ_APP_ID")),
            secret_env=str(bot_raw.get("secret_env", "QQ_APP_SECRET")),
            sandbox=bool(bot_raw.get("sandbox", False)),
            public_messages=bool(intents_raw.get("public_messages", True)),
        ),
        agy=AgyConfig(
            binary=str(agy_raw.get("binary", "/home/atipiu-home/.local/bin/agy")),
            model=str(agy_raw.get("model", "gemini-4-hydrogen")),
            effort=str(agy_raw.get("effort", "low")),
            timeout_seconds=float(agy_raw.get("timeout_seconds", 90.0)),
            workspace=str(agy_raw.get("workspace", str(root / "knowledge"))),
            schema_path=str(agy_raw.get("schema_path", str(root / "schema.json"))),
            diagnostics_path=str(
                agy_raw.get("diagnostics_path", str(root / "diagnostics.yaml"))
            ),
            max_concurrent=int(agy_raw.get("max_concurrent", 3)),
        ),
        reply=ReplyConfig(
            ack_delay_seconds=float(reply_raw.get("ack_delay_seconds", 4.5)),
            ack_text=str(reply_raw.get("ack_text", "🔍 正在为您分析排查中，请稍候...")),
            chunk_size=int(reply_raw.get("chunk_size", 1350)),
        ),
        session=SessionConfig(
            ttl_seconds=int(sess_raw.get("ttl_seconds", 21600)),
            max_turns=int(sess_raw.get("max_turns", 20)),
            diag_cache_ttl_seconds=int(sess_raw.get("diag_cache_ttl_seconds", 86400)),
        ),
        security=SecurityConfig(
            rate_limit_count=int(sec_raw.get("rate_limit_count", 8)),
            rate_limit_window_seconds=int(sec_raw.get("rate_limit_window_seconds", 60)),
            max_input_chars=int(sec_raw.get("max_input_chars", 12000)),
            max_warnings_before_block=int(sec_raw.get("max_warnings_before_block", 3)),
            warning_decay_seconds=int(sec_raw.get("warning_decay_seconds", 86400)),
            block_duration_seconds=int(sec_raw.get("block_duration_seconds", 900)),
            admin_openids=tuple(
                str(x).strip()
                for x in (
                    [sec_raw.get("admin_openids")]
                    if isinstance(sec_raw.get("admin_openids"), str)
                    else (sec_raw.get("admin_openids") or [])
                )
                if str(x).strip()
            ),
            admin_bind_code_env=str(sec_raw.get("admin_bind_code_env", "PIULINK_ADMIN_BIND_CODE")),
            admin_label=str(sec_raw.get("admin_label", "1522760512")),
        ),
        database=DatabaseConfig(
            path=str(db_raw.get("path", str(root / "data" / "support.db"))),
        ),
        log_server=LogServerConfig(
            endpoint=str(
                log_raw.get("endpoint", "https://47.93.41.226:8443/piulink/v1/diagnostics")
            ),
            timeout_seconds=float(log_raw.get("timeout_seconds", 18.0)),
            max_payload_bytes=int(log_raw.get("max_payload_bytes", 16384)),
            read_token_env=str(log_raw.get("read_token_env", "PIULINK_DIAGNOSTICS_READ_TOKEN")),
            verify_tls=bool(log_raw.get("verify_tls", True)),
        ),
        code_index=CodeIndexConfig(
            path=str(code_raw.get("path", str(root / "knowledge" / "code_index.json"))),
            max_results=int(code_raw.get("max_results", 3)),
            max_chars=int(code_raw.get("max_chars", 950)),
            min_score=float(code_raw.get("min_score", 4.5)),
        ),
    )
