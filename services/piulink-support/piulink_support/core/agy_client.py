from __future__ import annotations

import asyncio
import json
import logging
import os
from dataclasses import dataclass
from typing import Any, Optional

from .prompts import PromptBuilder, load_knowledge_bundle

logger = logging.getLogger("piulink.agy")


@dataclass
class AgyReply:
    is_piulink_related: bool
    is_malicious: bool
    reply_text: str
    intent: str
    diagnostic_ids: list[str]
    needs_log_upload_consent: bool
    conversation_id: Optional[str]
    needs_ticket: bool = False
    ticket_type: str = "none"
    abuse_reason: Optional[str] = None
    context_summary: Optional[str] = None
    escalate_reason: Optional[str] = None
    resolution_summary: Optional[str] = None


class AgyClient:
    def __init__(
        self,
        *,
        binary: str,
        workspace: str,
        schema_path: str,
        diagnostics_path: Optional[str] = None,
        model: str = "gemini-4-hydrogen",
        effort: str = "low",
        timeout_seconds: float = 90.0,
    ) -> None:
        self.binary = binary
        self.workspace = workspace
        self.schema_path = schema_path
        self.diagnostics_path = diagnostics_path
        self.model = model
        self.effort = effort
        self.timeout_seconds = timeout_seconds
        self._prompt_builder = PromptBuilder(
            load_knowledge_bundle(workspace, diagnostics_path=diagnostics_path)
        )

    def build_prompt(
        self,
        user_message: str,
        *,
        is_new_session: bool,
        channel: str,
        context_summary: str = "",
        recent_messages: list[dict[str, str]] | None = None,
        diagnostic_logs_context: str = "",
        session_receipts_hint: str = "",
        code_context: str = "",
        passive_context: str = "",
    ) -> str:
        return self._prompt_builder.build(
            user_message,
            is_new_session=is_new_session,
            channel=channel,
            context_summary=context_summary,
            recent_messages=recent_messages,
            diagnostic_logs_context=diagnostic_logs_context,
            session_receipts_hint=session_receipts_hint,
            code_context=code_context,
            passive_context=passive_context,
        )

    async def ask(
        self,
        *,
        prompt: str,
        channel: str = "group",
        conversation_id: Optional[str] = None,
        context_summary: str = "",
        recent_messages: list[dict[str, str]] | None = None,
        diagnostic_logs_context: str = "",
        session_receipts_hint: str = "",
        code_context: str = "",
        passive_context: str = "",
        media_paths: list[str] | None = None,
        media_dir: str | None = None,
    ) -> AgyReply:
        effective_prompt = prompt
        if media_paths:
            joined = "\n".join(f"- {p}" for p in media_paths)
            effective_prompt = (
                f"{prompt}\n\n[用户附带了图片或视频抽帧画面，请使用 Read 工具查看以下图片并结合画面内容分析：\n{joined}\n]"
            )

        reply, rc, err_text = await self._invoke(
            prompt=effective_prompt,
            channel=channel,
            conversation_id=conversation_id,
            context_summary=context_summary,
            recent_messages=recent_messages,
            diagnostic_logs_context=diagnostic_logs_context,
            session_receipts_hint=session_receipts_hint,
            code_context=code_context,
            passive_context=passive_context,
            media_dir=media_dir,
        )

        # Auto-recover on transient proxy/network EOF or expired conversation ID
        lowered_err = err_text.lower()
        is_transient_net = any(
            k in lowered_err
            for k in ("eof", "connection reset", "tls handshake", "broken pipe", "temporarily unavailable")
        )
        if rc != 0 and "login" not in lowered_err:
            if conversation_id:
                logger.warning(
                    "AGY resume failed for conversation %s (rc=%s), retrying as fresh session with context summary.",
                    conversation_id,
                    rc,
                )
                reply, rc, err_text = await self._invoke(
                    prompt=effective_prompt,
                    channel=channel,
                    conversation_id=None,
                    context_summary=context_summary,
                    recent_messages=recent_messages,
                    diagnostic_logs_context=diagnostic_logs_context,
                    session_receipts_hint=session_receipts_hint,
                    code_context=code_context,
                    passive_context=passive_context,
                    media_dir=media_dir,
                )
            elif is_transient_net:
                logger.warning("AGY transient network error (rc=%s), retrying once after 0.8s.", rc)
                await asyncio.sleep(0.8)
                reply, rc, err_text = await self._invoke(
                    prompt=effective_prompt,
                    channel=channel,
                    conversation_id=None,
                    context_summary=context_summary,
                    recent_messages=recent_messages,
                    diagnostic_logs_context=diagnostic_logs_context,
                    session_receipts_hint=session_receipts_hint,
                    code_context=code_context,
                    passive_context=passive_context,
                    media_dir=media_dir,
                )

        return reply

    async def _invoke(
        self,
        *,
        prompt: str,
        channel: str,
        conversation_id: Optional[str],
        context_summary: str,
        recent_messages: list[dict[str, str]] | None,
        diagnostic_logs_context: str = "",
        session_receipts_hint: str = "",
        code_context: str = "",
        passive_context: str = "",
        media_dir: str | None = None,
    ) -> tuple[AgyReply, int, str]:
        is_new = not bool(conversation_id)
        full_prompt = self.build_prompt(
            prompt,
            is_new_session=is_new,
            channel=channel,
            context_summary=context_summary,
            recent_messages=recent_messages,
            diagnostic_logs_context=diagnostic_logs_context,
            session_receipts_hint=session_receipts_hint,
            code_context=code_context,
            passive_context=passive_context,
        )

        settings_path = os.path.join(os.path.dirname(self.schema_path), "agy_sandbox_settings.json")
        cmd = [
            self.binary,
            "-p",
            full_prompt,
            "--output-format",
            "json",
            "--json-schema",
            self.schema_path,
            "--disable-slash-commands",
            "--sandbox",
            "--dangerously-skip-permissions",
        ]
        if os.path.isfile(settings_path):
            cmd.extend(["--settings", settings_path])
        else:
            logger.warning("AGY sandbox settings file not found: %s", settings_path)
        if self.model:
            cmd.extend(["--model", self.model])
        if self.effort:
            cmd.extend(["--effort", self.effort])
        if media_dir:
            cmd.extend(["--add-dir", media_dir])
        if conversation_id:
            cmd.extend(["--conversation", conversation_id])

        env = os.environ.copy()
        env.setdefault("PATH", "/home/atipiu-home/.local/bin:/usr/local/bin:/usr/bin:/bin")
        env.setdefault("SSH_CONNECTION", "127.0.0.1 12345 127.0.0.1 22")
        env.setdefault("HTTPS_PROXY", "http://127.0.0.1:7897")
        env.setdefault("HTTP_PROXY", "http://127.0.0.1:7897")
        env.setdefault("NO_PROXY", "127.0.0.1,localhost,47.93.41.226")

        proc = await asyncio.create_subprocess_exec(
            *cmd,
            cwd=self.workspace,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=env,
        )

        try:
            stdout_b, stderr_b = await asyncio.wait_for(
                proc.communicate(), timeout=self.timeout_seconds
            )
        except asyncio.TimeoutError:
            proc.kill()
            await proc.wait()
            logger.warning("AGY CLI timed out after %.1fs", self.timeout_seconds)
            return (
                AgyReply(
                    is_piulink_related=True,
                    is_malicious=False,
                    reply_text="抱歉，当前排查分析耗时较长，请稍后重试，或回复「转人工」联系人工客服。",
                    intent="escalate_human",
                    diagnostic_ids=[],
                    needs_log_upload_consent=False,
                    conversation_id=conversation_id,
                    escalate_reason="agy_timeout",
                ),
                -1,
                "timeout",
            )

        stdout = stdout_b.decode("utf-8", errors="replace").strip()
        stderr = stderr_b.decode("utf-8", errors="replace").strip()
        combined_err = (stderr + "\n" + stdout).strip()

        if proc.returncode != 0:
            logger.error("AGY CLI exited %s: %s | %s", proc.returncode, stderr, stdout[:300])
            lowered = combined_err.lower()
            if "login" in lowered or "auth" in lowered or "sign in" in lowered:
                return (
                    AgyReply(
                        is_piulink_related=True,
                        is_malicious=False,
                        reply_text="客服 AI 引擎尚未完成账号登录授权，请联系管理员在服务器上执行 `agy login` 后重试。",
                        intent="escalate_human",
                        diagnostic_ids=[],
                        needs_log_upload_consent=False,
                        conversation_id=conversation_id,
                        escalate_reason="agy_not_logged_in",
                    ),
                    proc.returncode or 1,
                    combined_err,
                )
            return (
                AgyReply(
                    is_piulink_related=True,
                    is_malicious=False,
                    reply_text="抱歉，智能客服暂时遇到异常，请稍后再试，或回复「转人工」。",
                    intent="escalate_human",
                    diagnostic_ids=[],
                    needs_log_upload_consent=False,
                    conversation_id=conversation_id,
                    escalate_reason=f"agy_exit_{proc.returncode}",
                ),
                proc.returncode or 1,
                combined_err,
            )

        return self._parse_output(stdout, fallback_conv_id=conversation_id), 0, ""

    def _parse_output(self, stdout: str, fallback_conv_id: Optional[str]) -> AgyReply:
        if not stdout:
            return AgyReply(
                is_piulink_related=True,
                is_malicious=False,
                reply_text="暂时未获取到分析结果，请补充描述您遇到的 PiuLink 问题。",
                intent="qa",
                diagnostic_ids=[],
                needs_log_upload_consent=False,
                conversation_id=fallback_conv_id,
            )

        try:
            outer: Any = json.loads(stdout)
        except Exception:
            return AgyReply(
                is_piulink_related=True,
                is_malicious=False,
                reply_text=stdout[:1400],
                intent="qa",
                diagnostic_ids=[],
                needs_log_upload_consent=False,
                conversation_id=fallback_conv_id,
            )

        conv_id = fallback_conv_id
        payload: Any = outer

        if isinstance(outer, dict):
            conv_id = (
                outer.get("conversation_id")
                or outer.get("conversationId")
                or outer.get("session_id")
                or outer.get("sessionId")
                or fallback_conv_id
            )
            if "structured_output" in outer and isinstance(outer["structured_output"], dict):
                payload = outer["structured_output"]
            elif "response" in outer and outer["response"]:
                inner = outer["response"]
                if isinstance(inner, str):
                    try:
                        payload = json.loads(inner)
                    except Exception:
                        return AgyReply(
                            is_piulink_related=True,
                            is_malicious=False,
                            reply_text=inner[:1400],
                            intent="qa",
                            diagnostic_ids=[],
                            needs_log_upload_consent=False,
                            conversation_id=conv_id,
                        )
                elif isinstance(inner, dict):
                    payload = inner
            elif "result" in outer:
                inner = outer["result"]
                if isinstance(inner, str):
                    try:
                        payload = json.loads(inner)
                    except Exception:
                        return AgyReply(
                            is_piulink_related=True,
                            is_malicious=False,
                            reply_text=inner[:1400],
                            intent="qa",
                            diagnostic_ids=[],
                            needs_log_upload_consent=False,
                            conversation_id=conv_id,
                        )
                elif isinstance(inner, dict):
                    payload = inner

        if not isinstance(payload, dict):
            return AgyReply(
                is_piulink_related=True,
                is_malicious=False,
                reply_text=str(payload)[:1400],
                intent="qa",
                diagnostic_ids=[],
                needs_log_upload_consent=False,
                conversation_id=conv_id,
            )

        return AgyReply(
            is_piulink_related=bool(payload.get("is_piulink_related", True)),
            is_malicious=bool(payload.get("is_malicious", False)),
            reply_text=str(payload.get("reply_text") or "请问您遇到什么具体问题？"),
            intent=str(payload.get("intent") or "qa"),
            diagnostic_ids=[str(x) for x in (payload.get("diagnostic_ids") or [])],
            needs_log_upload_consent=bool(payload.get("needs_log_upload_consent", False)),
            conversation_id=conv_id,
            needs_ticket=bool(payload.get("needs_ticket", False)),
            ticket_type=str(payload.get("ticket_type") or "none"),
            abuse_reason=payload.get("abuse_reason"),
            context_summary=payload.get("context_summary"),
            escalate_reason=payload.get("escalate_reason"),
            resolution_summary=payload.get("resolution_summary"),
        )
