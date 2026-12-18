from __future__ import annotations

import logging
from dataclasses import dataclass, field
from typing import Any, Optional

import httpx

logger = logging.getLogger("piulink.log_reader")

HOST_PLATFORMS = frozenset({"windows-host", "macos-host", "linux-host"})
MOBILE_PLATFORMS = frozenset({"android", "ios", "harmony-client"})
DESKTOP_CLIENT_PLATFORMS = frozenset({"windows-client", "macos-client", "linux-client", "web"})


def infer_device_role(platform: str) -> str:
    p = (platform or "").strip().lower()
    if p in HOST_PLATFORMS:
        return "host"
    if p in MOBILE_PLATFORMS:
        return "mobile_client"
    if p in DESKTOP_CLIENT_PLATFORMS:
        return "desktop_client"
    return "unknown"


@dataclass(frozen=True)
class DiagnosticReport:
    receipt: str
    received_at: str
    platform: str
    version: str
    description: str
    total_events: int
    error_count: int
    warning_count: int
    has_crash: bool
    has_connection_failure: bool
    highest_level: str
    events: list[dict[str, Any]] = field(default_factory=list)

    @property
    def device_role(self) -> str:
        return infer_device_role(self.platform)

    @classmethod
    def from_api_dict(cls, data: dict[str, Any]) -> "DiagnosticReport":
        summary = data.get("summary") if isinstance(data.get("summary"), dict) else {}
        events = data.get("events") if isinstance(data.get("events"), list) else []
        return cls(
            receipt=str(data.get("receipt") or ""),
            received_at=str(data.get("receivedAt") or ""),
            platform=str(data.get("platform") or "unknown"),
            version=str(data.get("version") or "unknown"),
            description=str(data.get("description") or ""),
            total_events=int(summary.get("totalEvents", len(events)) or 0),
            error_count=int(summary.get("errorCount", 0) or 0),
            warning_count=int(summary.get("warningCount", 0) or 0),
            has_crash=bool(summary.get("hasCrash", False)),
            has_connection_failure=bool(summary.get("hasConnectionFailure", False)),
            highest_level=str(summary.get("highestLevel") or "info"),
            events=[e for e in events if isinstance(e, dict)],
        )


@dataclass
class LogFetchResult:
    reports: list[DiagnosticReport] = field(default_factory=list)
    missing: list[str] = field(default_factory=list)
    error: Optional[str] = None


class LogReader:
    """Async read-only client for GET /piulink/v1/diagnostics supporting multi-device receipt lookup."""

    def __init__(
        self,
        endpoint: str,
        *,
        read_token: str = "",
        timeout_seconds: float = 12.0,
        verify_tls: bool = True,
    ) -> None:
        self.endpoint = endpoint.rstrip("/")
        self.read_token = read_token.strip()
        self.timeout_seconds = timeout_seconds
        self.verify_tls = verify_tls

    @property
    def is_configured(self) -> bool:
        return bool(self.read_token)

    def _headers(self) -> dict[str, str]:
        return {
            "Authorization": f"Bearer {self.read_token}",
            "Accept": "application/json",
        }

    async def fetch_by_receipts(
        self,
        receipts: list[str],
        *,
        priority_only: bool = True,
        min_level: Optional[str] = None,
    ) -> LogFetchResult:
        """Fetch one or multiple (up to 8) uploaded diagnostic reports by receipt ID."""
        cleaned: list[str] = []
        seen: set[str] = set()
        for r in receipts:
            rc = r.strip().lower()
            if rc and rc not in seen:
                seen.add(rc)
                cleaned.append(rc)
            if len(cleaned) >= 8:
                break

        if not cleaned:
            return LogFetchResult()

        if not self.is_configured:
            return LogFetchResult(error="read_token_not_configured")

        params: dict[str, str] = {}
        if priority_only:
            params["priority_only"] = "1"
        if min_level:
            params["min_level"] = min_level

        try:
            async with httpx.AsyncClient(
                timeout=self.timeout_seconds,
                trust_env=False,
                verify=self.verify_tls,
            ) as client:
                if len(cleaned) == 1:
                    url = f"{self.endpoint}/{cleaned[0]}"
                    resp = await client.get(url, params=params, headers=self._headers())
                    if resp.status_code == 404:
                        return LogFetchResult(missing=[cleaned[0]])
                    resp.raise_for_status()
                    body = resp.json()
                    if isinstance(body, dict) and body.get("receipt"):
                        return LogFetchResult(reports=[DiagnosticReport.from_api_dict(body)])
                    return LogFetchResult(missing=[cleaned[0]])

                params["receipts"] = ",".join(cleaned)
                resp = await client.get(self.endpoint, params=params, headers=self._headers())
                resp.raise_for_status()
                body = resp.json()
                reports = [
                    DiagnosticReport.from_api_dict(item)
                    for item in (body.get("reports") or [])
                    if isinstance(item, dict)
                ]
                missing = [str(m) for m in (body.get("missing") or [])]
                return LogFetchResult(reports=reports, missing=missing)
        except httpx.HTTPStatusError as exc:
            logger.warning("LogReader HTTP %s for receipts %s", exc.response.status_code, cleaned)
            return LogFetchResult(error=f"http_{exc.response.status_code}")
        except Exception as exc:
            logger.warning("LogReader failed for receipts %s: %s", cleaned, exc)
            return LogFetchResult(error=str(exc))

    @staticmethod
    def format_reports_for_prompt(
        result: LogFetchResult, *, max_events_per_report: int = 12
    ) -> tuple[str, str]:
        """Format fetched reports into (diagnostic_logs_context, session_receipts_hint) for AGY."""
        if result.error == "read_token_not_configured":
            return (
                "",
                "用户提供了诊断日志回执编号，但本机客服未配置日志只读 Token（PIULINK_DIAGNOSTICS_READ_TOKEN），无法自动拉取服务端日志；请勿编造日志内容，可引导用户提供关键报错截图或症状。",
            )

        if result.error:
            return (
                "",
                f"尝试拉取用户提供的诊断日志回执时遇到临时错误（{result.error}），请勿编造日志内容，可先按用户描述排查并提醒稍后重试。",
            )

        sections: list[str] = []
        roles: set[str] = set()
        platforms: list[str] = []

        for report in result.reports:
            roles.add(report.device_role)
            platforms.append(f"{report.platform}({report.receipt[:8]}...)")
            flags: list[str] = []
            if report.has_crash:
                flags.append("含崩溃")
            if report.has_connection_failure:
                flags.append("含连接失败")
            flag_str = f"，标记：{'/'.join(flags)}" if flags else ""
            header = (
                f"### 回执 `{report.receipt}` | 平台 `{report.platform}` ({report.device_role}) "
                f"| 版本 `{report.version}` | 接收时间 `{report.received_at}`\n"
                f"- 事件统计：共 {report.total_events} 条，ERROR={report.error_count}，WARN={report.warning_count}，"
                f"最高级别={report.highest_level}{flag_str}"
            )
            lines = [header]
            if report.description:
                lines.append(f"- 用户/系统描述：{report.description}")

            if report.events:
                lines.append("- 优先事件（ERROR/WARN/关键失败事件）：")
                for ev in report.events[-max_events_per_report:]:
                    lvl = str(ev.get("level", "info")).upper()
                    code = ev.get("code", "")
                    ts = ev.get("time", "")
                    extras = []
                    for k in ("reason", "symbol", "status", "port", "value", "elapsedMs"):
                        if k in ev and ev[k] not in (None, ""):
                            extras.append(f"{k}={ev[k]}")
                    extra_str = f" ({', '.join(extras)})" if extras else ""
                    lines.append(f"  * [{lvl}] t={ts} {code}{extra_str}")
            else:
                lines.append("- 优先事件：未检出 ERROR/WARN 级别事件（全部为 INFO/DEBUG）。")
            sections.append("\n".join(lines))

        if result.missing:
            sections.append(
                f"### 未查到或已过期的回执：{', '.join(result.missing)}"
            )

        logs_context = "\n\n".join(sections)

        hint = ""
        if len(result.reports) >= 2 and ("host" in roles and (roles & {"mobile_client", "desktop_client"})):
            hint = (
                f"已同时获取跨端诊断日志（{', '.join(platforms)}），请对照被控端与控制端的 ERROR/WARN 事件及时间轴进行联合定位。"
            )
        elif len(result.reports) == 1:
            only = result.reports[0]
            if only.device_role == "host":
                hint = (
                    f"当前仅获取了被控端（{only.platform}）日志。如涉及连接/P2P/黑屏/无声等跨端问题且单端不足以定论，"
                    "请先给出被控端日志可见线索，并主动提示用户在控制端（手机/平板或另一台电脑）的 PiuLink 设置里点击「上传诊断日志」，把 20 位回执编号发给你做双端联合排查。"
                )
            elif only.device_role in {"mobile_client", "desktop_client"}:
                hint = (
                    f"当前仅获取了控制端（{only.platform}）日志。如涉及连接/P2P/黑屏/无声等跨端问题且单端不足以定论，"
                    "请先给出控制端日志可见线索，并主动提示用户在被控端电脑的 PiuLink 设置里点击「上传诊断日志」，把 20 位回执编号发给你做双端联合排查。"
                )
        elif result.missing and not result.reports:
            hint = "用户提供的回执编号在服务端未找到或已过期，请礼貌提示用户核对 20 位回执编号，或在客户端重新点击「上传诊断日志」。"

        return logs_context, hint
