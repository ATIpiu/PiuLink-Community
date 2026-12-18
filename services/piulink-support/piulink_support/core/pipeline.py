from __future__ import annotations

import asyncio
import hmac
import json
import logging
import time
from typing import Any, Callable, Coroutine, Optional

from piulink_support.bot.media_processor import MediaProcessor
from piulink_support.diagnostics.code_retriever import CodeKnowledgeRetriever
from piulink_support.diagnostics.log_reader import LogReader
from piulink_support.diagnostics.log_uploader import LogUploader
from piulink_support.diagnostics.manager import DiagnosticManager
from piulink_support.storage.cache import DiagnosticCacheStore
from piulink_support.storage.db import Database
from piulink_support.storage.penalties import PenaltyStore
from piulink_support.storage.sessions import SessionManager
from piulink_support.storage.tickets import TicketStore

from .agy_client import AgyClient, AgyReply
from .fast_responder import FastReply, FastResponder
from .security_guard import SecurityGuard

logger = logging.getLogger("piulink.pipeline")

SendFn = Callable[[str, int], Coroutine[Any, Any, Optional[str]]]


class SupportPipeline:
    """Orchestrates security, fast-path QA, receipt log lookup, media extraction, AGY inference, and tickets."""

    def __init__(
        self,
        *,
        db: Database,
        sessions: SessionManager,
        cache: DiagnosticCacheStore,
        penalties: PenaltyStore,
        tickets: TicketStore,
        agy: AgyClient,
        diagnostics: DiagnosticManager,
        uploader: LogUploader,
        guard: SecurityGuard,
        fast: FastResponder,
        media: MediaProcessor,
        log_reader: Optional[LogReader] = None,
        code_retriever: Optional[CodeKnowledgeRetriever] = None,
        admin_openids: tuple[str, ...] = (),
        admin_bind_code: str = "",
        admin_label: str = "1522760512",
        ack_delay_seconds: float = 4.5,
        ack_text: str = "🔍 正在为您分析排查中，请稍候...",
        max_concurrent_agy: int = 3,
    ) -> None:
        self.db = db
        self.sessions = sessions
        self.cache = cache
        self.penalties = penalties
        self.tickets = tickets
        self.agy = agy
        self.diagnostics = diagnostics
        self.uploader = uploader
        self.log_reader = log_reader
        self.code_retriever = code_retriever
        self._admin_openids = {x.strip() for x in admin_openids if x and x.strip()}
        self._admin_bind_code = admin_bind_code.strip()
        self.admin_label = admin_label.strip() or "1522760512"
        self.guard = guard
        self.fast = fast
        self.media = media
        self.ack_delay_seconds = ack_delay_seconds
        self.ack_text = ack_text
        self._agy_semaphore = asyncio.Semaphore(max_concurrent_agy)

    async def is_admin(self, user_id: str) -> bool:
        if not user_id:
            return False
        if user_id in self._admin_openids:
            return True
        return await self.sessions.is_admin_openid(user_id)

    async def resolve_effective_session_key(
        self,
        *,
        default_session_key: str,
        group_id: str = "",
        user_id: str,
        ref_msg_id: Optional[str],
        mentioned_user_ids: list[str] | None = None,
    ) -> str:
        if await self.is_admin(user_id):
            if ref_msg_id:
                rec = await self.sessions.get_message_record_by_qq_id(ref_msg_id)
                if rec is not None and rec.session_key:
                    return rec.session_key
            if group_id and mentioned_user_ids:
                for target_uid in mentioned_user_ids:
                    if target_uid and target_uid != user_id:
                        return f"group:{group_id}:{target_uid}"
        return default_session_key

    async def record_passive_group_message(
        self,
        *,
        group_id: str,
        user_id: str,
        content: str,
        attachments: list[Any],
        qq_msg_id: Optional[str],
    ) -> None:
        await self.db.init()
        redacted = self.diagnostics.redact_sensitive_text(content or "")
        att_dicts: list[dict[str, Any]] = []
        for att in (attachments or [])[:2]:
            url = getattr(att, "url", None) or (att.get("url") if isinstance(att, dict) else None)
            if not url:
                continue
            att_dicts.append(
                {
                    "url": str(url),
                    "content_type": str(
                        getattr(att, "content_type", None)
                        or (att.get("content_type") if isinstance(att, dict) else "")
                        or ""
                    ),
                    "filename": str(
                        getattr(att, "filename", None)
                        or (att.get("filename") if isinstance(att, dict) else "")
                        or ""
                    ),
                }
            )
        if not redacted and not att_dicts:
            return
        await self.sessions.record_passive_message(
            group_id=group_id,
            user_id=user_id,
            content=redacted,
            attachments=att_dicts,
            qq_msg_id=qq_msg_id,
        )

    @staticmethod
    def _parse_group_session_key(session_key: str) -> tuple[str, str]:
        parts = session_key.split(":", 2)
        if len(parts) == 3 and parts[0] == "group":
            return parts[1], parts[2]
        return "", ""

    @staticmethod
    def _format_passive_context(
        passive_msgs: list[Any],
        *,
        current_text: str,
        max_chars: int = 600,
    ) -> str:
        if not passive_msgs:
            return ""
        lines: list[str] = []
        used = 0
        cur_norm = current_text.strip()
        for pm in passive_msgs:
            text = (pm.content or "").strip()
            att_note = f" [附带{len(pm.attachments)}个附件]" if pm.attachments else ""
            if not text and not att_note:
                continue
            if text == cur_norm and not att_note:
                continue
            line = f"- {text}{att_note}"
            if used + len(line) + 1 > max_chars:
                break
            lines.append(line)
            used += len(line) + 1
        return "\n".join(lines)

    async def process(
        self,
        *,
        session_key: str,
        channel: str,
        user_id: str,
        content: str,
        attachments: list[Any],
        incoming_msg_id: Optional[str],
        ref_msg_id: Optional[str],
        mentioned_user_ids: Optional[list[str]] = None,
        send_text: SendFn,
        send_chunked: Callable[[str, int, SendFn], Coroutine[Any, Any, tuple[int, Optional[str]]]],
    ) -> None:
        try:
            await self._process_inner(
                session_key=session_key,
                channel=channel,
                user_id=user_id,
                content=content,
                attachments=attachments,
                incoming_msg_id=incoming_msg_id,
                ref_msg_id=ref_msg_id,
                mentioned_user_ids=mentioned_user_ids,
                send_text=send_text,
                send_chunked=send_chunked,
            )
        except Exception as exc:
            logger.exception("Unhandled error in SupportPipeline.process(%s): %s", session_key, exc)
            try:
                await send_text("抱歉，客服助手处理您的消息时遇到异常，请稍后重试。", 1)
            except Exception as send_exc:
                logger.warning("Failed to send top-level error fallback for %s: %s", session_key, send_exc)

    async def _process_inner(
        self,
        *,
        session_key: str,
        channel: str,
        user_id: str,
        content: str,
        attachments: list[Any],
        incoming_msg_id: Optional[str],
        ref_msg_id: Optional[str],
        mentioned_user_ids: Optional[list[str]] = None,
        send_text: SendFn,
        send_chunked: Callable[[str, int, SendFn], Coroutine[Any, Any, tuple[int, Optional[str]]]],
    ) -> None:
        await self.db.init()

        # 0. Admin identity binding & lookup commands
        stripped_raw = (content or "").strip()
        if stripped_raw.lower().startswith("/bind-admin"):
            parts = stripped_raw.split(maxsplit=1)
            supplied = parts[1].strip() if len(parts) > 1 else ""
            if not self._admin_bind_code:
                await send_text("管理员绑定口令未配置（PIULINK_ADMIN_BIND_CODE）。", 1)
                return
            if supplied and hmac.compare_digest(supplied, self._admin_bind_code):
                await self.sessions.add_admin_openid(user_id, label=self.admin_label)
                await send_text(
                    f"✅ 已绑定管理员身份（QQ {self.admin_label}）。以后在群内引用任意客服回复并 @我，即可直接介入该用户的排查会话；开头加 `/note ` 可仅写入备注。",
                    1,
                )
            else:
                await send_text("❌ 绑定口令不正确。", 1)
            return

        if stripped_raw.lower() == "/whoami":
            admin_flag = "（已绑定管理员）" if await self.is_admin(user_id) else ""
            await send_text(f"当前 OpenID：`{user_id}` {admin_flag}".strip(), 1)
            return

        is_admin_user = await self.is_admin(user_id)
        quoted_record = (
            await self.sessions.get_message_record_by_qq_id(ref_msg_id)
            if ref_msg_id
            else None
        )
        is_admin_intervention = False
        if is_admin_user and quoted_record is not None and quoted_record.session_key and quoted_record.session_key != session_key:
            logger.info(
                "Admin (%s) intervening into session %s via quoted msg %s",
                self.admin_label,
                quoted_record.session_key,
                ref_msg_id,
            )
            session_key = quoted_record.session_key
            is_admin_intervention = True
        elif is_admin_user and channel == "group" and mentioned_user_ids:
            grp_id, _ = self._parse_group_session_key(session_key)
            for target_uid in mentioned_user_ids:
                if grp_id and target_uid and target_uid != user_id:
                    session_key = f"group:{grp_id}:{target_uid}"
                    is_admin_intervention = True
                    logger.info(
                        "Admin (%s) intervening into session %s via @mention",
                        self.admin_label,
                        session_key,
                    )
                    break

        # Fetch target user's recent passive group messages (non-@ context)
        ctx_group_id, ctx_user_id = self._parse_group_session_key(session_key)
        passive_msgs = (
            await self.sessions.get_recent_passive_messages(
                group_id=ctx_group_id,
                user_id=ctx_user_id,
                max_age_seconds=1800,
                limit=6,
            )
            if (channel == "group" and ctx_group_id and ctx_user_id)
            else []
        )

        effective_attachments = list(attachments or [])
        if not effective_attachments and passive_msgs:
            now_ts = int(time.time())
            for pm in reversed(passive_msgs):
                if pm.attachments and (now_ts - pm.created_at) <= 180:
                    effective_attachments = list(pm.attachments)
                    break

        media_dir: Optional[str] = None
        media_paths: list[str] = []
        if effective_attachments:
            media_dir, media_paths = await self.media.prepare_attachment_frames(effective_attachments)
            if not media_paths and attachments:
                has_audio = any(
                    str(getattr(a, "content_type", "") or "").lower().startswith("audio/")
                    for a in attachments
                )
                if has_audio or not content:
                    await send_text(
                        "暂不支持直接收听语音或无法解析该附件，请用文字描述具体现象，或发送清晰的报错截图/视频。",
                        1,
                    )
                    return

        if not content and not media_paths:
            await send_text(
                "你好！我是 PiuLink 智能客服，有什么 PiuLink 使用或排查问题直接告诉我就可以。",
                1,
            )
            return

        if not content and media_paths:
            content = "请查看我发送的截图或视频抽帧画面，结合 PiuLink 知识库分析画面中的问题现象或报错并给出排查建议。"

        # 1. Penalty cooldown check (skip for bound admin)
        if not is_admin_user:
            penalty = await self.penalties.get_status(user_id)
            if penalty.is_blocked:
                mins = max(1, (penalty.remaining_block_seconds + 59) // 60)
                await send_text(f"⏳ 您当前处于临时冷却期，请约 {mins} 分钟后再试。", 1)
                return

            # 2. Layer-1 deterministic security & rate-limit check
            verdict = self.guard.inspect_message(user_id, content)
            if not verdict.allowed:
                await self._issue_warning(
                    user_id=user_id,
                    session_key=session_key,
                    category=verdict.category,
                    reason=verdict.reason,
                    raw_snippet=self.diagnostics.redact_sensitive_text(content),
                    send_fn=send_text,
                )
                return

        target_owner_id = ctx_user_id or user_id
        session, rolled_over = await self.sessions.get_or_create(
            session_key, channel=channel, user_id=target_owner_id
        )
        redacted_content = self.diagnostics.redact_sensitive_text(content)

        # Silent admin note into target user's session: `/note ...` or `备注：...`
        if is_admin_intervention:
            note_body = ""
            if stripped_raw.lower().startswith("/note "):
                note_body = redacted_content[6:].strip()
            elif stripped_raw.startswith(("备注：", "备注:")):
                note_body = redacted_content[3:].strip()
            if note_body:
                note_entry = f"[管理员(QQ {self.admin_label})备注] {note_body}"
                await self.sessions.append_message(
                    session_key, "user", note_entry, qq_msg_id=incoming_msg_id
                )
                merged_summary = (
                    f"{session.context_summary} | 管理员备注：{note_body}"
                    if session.context_summary
                    else f"管理员备注：{note_body}"
                )
                await self.sessions.update(session_key, context_summary=merged_summary[:1000])
                await send_text("✅ 已将该备注写入对应用户的排查上下文。", 1)
                return

        # 3. Built-in fast commands
        lower = content.lower()
        if lower in {"/help", "帮助", "菜单"}:
            await send_text(
                "PiuLink 智能客服：\n"
                "1. 直接描述安装、配对、连接、黑屏、无声、端口或 P2P 问题；\n"
                "2. 发送客户端「上传诊断日志」生成的 20 位回执编号，可自动拉取并联合分析电脑端 + 手机端日志；\n"
                "3. 发送 `/reset` 重置当前排查会话；发送 `转人工` 登记人工处理工单。",
                1,
            )
            return

        if lower in {"/reset", "重置", "新对话"}:
            await self.sessions.reset(session_key)
            await send_text("已为您重置当前排查会话与上下文缓存，请重新描述您遇到的 PiuLink 问题。", 1)
            return

        if lower in {"转人工", "/human", "人工客服"}:
            ticket_id = await self.tickets.create(
                session_key,
                ticket_type="escalate_human",
                issue_summary=redacted_content,
                escalated=True,
                status="open",
            )
            await self.sessions.update(session_key, status="escalated")
            await send_text(
                f"已为您登记人工客服工单（编号 #{ticket_id}），请稍候人工支持人员查看处理。",
                1,
            )
            return

        if (
            channel == "group"
            and session.status == "awaiting_upload_consent"
            and content in {"确认上传", "同意上传", "确认", "同意"}
        ):
            await self._handle_group_log_upload(
                session_key, session.last_diagnostic_payload, session.last_diag_hash, send_text
            )
            return

        # 4. Off-topic pre-filter & fast responder (<10ms)
        has_active_session = session.turn_count > 0 or bool(session.agy_conversation_id)
        mentioned_receipts = self.diagnostics.extract_receipts(redacted_content)
        if (
            not is_admin_intervention
            and not media_paths
            and not mentioned_receipts
            and self.guard.is_obviously_off_topic(content, has_active_session=has_active_session)
        ):
            await send_text(
                "抱歉，我是 PiuLink 专属技术客服，仅回答与 PiuLink 远程桌面、游戏串流、配对及故障排查相关的问题。",
                1,
            )
            return

        diag_payload = self.diagnostics.extract_json_payload(redacted_content)
        instant = (
            None
            if (media_paths or is_admin_intervention)
            else self.fast.match_instant(
                redacted_content,
                has_active_session=has_active_session,
                has_json_payload=diag_payload is not None,
                has_receipts=bool(mentioned_receipts),
            )
        )
        if instant is not None:
            await self.sessions.append_message(
                session_key, "user", redacted_content, qq_msg_id=incoming_msg_id
            )
            await self.sessions.update(
                session_key,
                status=instant.status,
                increment_turn=True,
                context_summary=instant.context_summary,
            )
            _, sent_id = await send_chunked(instant.reply_text, 1, send_text)
            await self.sessions.append_message(
                session_key, "assistant", instant.reply_text, qq_msg_id=sent_id
            )
            return

        stored_user_text = (
            f"[管理员(QQ {self.admin_label})介入] {redacted_content}"
            if is_admin_intervention
            else redacted_content
        )
        await self.sessions.append_message(
            session_key, "user", stored_user_text, qq_msg_id=incoming_msg_id
        )

        # Resolve quoted message context
        agy_prompt = redacted_content
        if is_admin_intervention and quoted_record is not None:
            agy_prompt = (
                f"[开发者/管理员(QQ {self.admin_label})引用了本会话中的消息并介入补充：{quoted_record.content[:400]}]\n\n"
                f"管理员介入说明：{redacted_content}\n"
                "（请以管理员的补充信息作为权威依据，结合该用户的历史排查上下文继续回复。）"
            )
        elif is_admin_intervention:
            agy_prompt = (
                f"[开发者/管理员(QQ {self.admin_label})正在协助定位本会话用户的当前问题]\n\n"
                f"管理员指令/说明：{redacted_content}\n"
                "（请结合该用户的历史排查上下文、已上传诊断日志和管理员说明给出具体定位与下一步建议。）"
            )
        elif ref_msg_id:
            if quoted_record is not None and quoted_record.session_key == session_key:
                agy_prompt = f"[用户引用了之前的消息：{quoted_record.content[:400]}]\n\n用户当前回复：{redacted_content}"
            elif quoted_record is not None and quoted_record.session_key != session_key:
                # Non-admin quoted another user's message: do NOT cross-pollinate sessions
                agy_prompt = redacted_content
            elif channel == "group" and not media_paths:
                await send_text(
                    "⚠️ 未找到被引用消息的缓存记录，请把报错文字或截图和问题**一起 @我发送**，或直接**私聊我**发送。",
                    1,
                )
                return

        if (
            channel == "group"
            and not media_paths
            and not ref_msg_id
            and not passive_msgs
            and any(
                k in content
                for k in ("刚发的图", "上面那张图", "上面的图", "刚发的视频", "上面那个视频", "看下图", "看下视频")
            )
        ):
            await send_text(
                "⚠️ 暂未收到你之前发送的图片/视频，请把截图/视频和问题**一起 @我发送**（或直接私聊我发送）。",
                1,
            )
            return

        # 5. Fetch uploaded diagnostic logs by receipt(s) & correlate across devices in this session
        diagnostic_logs_context = ""
        session_receipts_hint = ""
        fetched_event_codes: list[str] = []
        fetched_platforms: list[str] = []
        prior_receipts = await self.sessions.get_session_receipts(session_key, limit=6)
        if mentioned_receipts:
            combined_receipts = list(dict.fromkeys([r.receipt for r in prior_receipts] + mentioned_receipts))[-8:]
            if self.log_reader is not None:
                fetch_result = await self.log_reader.fetch_by_receipts(
                    combined_receipts, priority_only=True
                )
                for report in fetch_result.reports:
                    if report.platform:
                        fetched_platforms.append(report.platform)
                    for ev in report.events[:12]:
                        ev_code = str(ev.get("code") or "").strip()
                        if ev_code:
                            fetched_event_codes.append(ev_code)
                    await self.sessions.record_receipt(
                        session_key,
                        report.receipt,
                        platform=report.platform,
                        device_role=report.device_role,
                        summary=f"err={report.error_count},warn={report.warning_count},v={report.version}",
                    )
                diagnostic_logs_context, session_receipts_hint = (
                    self.log_reader.format_reports_for_prompt(fetch_result)
                )
            else:
                for rc in mentioned_receipts:
                    await self.sessions.record_receipt(session_key, rc)
                session_receipts_hint = (
                    f"用户提供了诊断回执 {', '.join(mentioned_receipts)}，但日志查询模块未启用。"
                )
        elif prior_receipts:
            summary_list = ", ".join(
                f"{r.receipt}({r.platform or 'unknown'})" for r in prior_receipts
            )
            session_receipts_hint = f"本会话此前已关联诊断回执：{summary_list}。"

        # 6. Cache diagnostic JSON; in C2C auto-upload without confirmation
        auto_upload_task: Optional[asyncio.Task[Optional[str]]] = None
        if diag_payload is not None:
            payload_json = json.dumps(diag_payload, ensure_ascii=False)
            diag_hash, existing_receipt = await self.cache.cache_diagnostic(session_key, payload_json)
            await self.sessions.update(
                session_key,
                last_diagnostic_payload=payload_json,
                last_diag_hash=diag_hash,
            )
            if channel == "c2c" and existing_receipt is None:
                auto_upload_task = asyncio.create_task(
                    self._upload_and_record(
                        session_key=session_key, payload=diag_payload, diag_hash=diag_hash
                    )
                )
                def _on_auto_upload_done(t: asyncio.Task[Optional[str]]) -> None:
                    if t.cancelled():
                        return
                    exc = t.exception()
                    if exc is not None:
                        logger.warning("Background auto_upload_task failed for %s: %s", session_key, exc)
                auto_upload_task.add_done_callback(_on_auto_upload_done)

        # 6.5 Zero-token local code knowledge pre-retrieval (strict char cap)
        passive_context = self._format_passive_context(
            passive_msgs, current_text=redacted_content, max_chars=600
        )
        code_context = ""
        if self.code_retriever is not None:
            retrieval_query = f"{redacted_content}\n{passive_context}" if passive_context else redacted_content
            code_context = self.code_retriever.format_for_prompt(
                retrieval_query,
                event_codes=fetched_event_codes,
                platforms=fetched_platforms,
            )

        # 7. Invoke AGY with semaphore & ack timer
        recent_msgs = None
        if rolled_over or is_admin_intervention or (not session.agy_conversation_id and session.context_summary):
            recent_msgs = await self.sessions.get_recent_messages(session_key, limit=6)

        next_seq = 1
        try:
            async def _run_agy() -> AgyReply:
                async with self._agy_semaphore:
                    return await self.agy.ask(
                        prompt=agy_prompt,
                        channel=channel,
                        conversation_id=session.agy_conversation_id,
                        context_summary=session.context_summary,
                        recent_messages=recent_msgs,
                        diagnostic_logs_context=diagnostic_logs_context,
                        session_receipts_hint=session_receipts_hint,
                        code_context=code_context,
                        passive_context=passive_context,
                        media_paths=media_paths or None,
                        media_dir=media_dir,
                    )

            agy_task = asyncio.create_task(_run_agy())
            done, _ = await asyncio.wait({agy_task}, timeout=self.ack_delay_seconds)
            if not done:
                try:
                    await send_text(self.ack_text, next_seq)
                    next_seq += 1
                except Exception as exc:
                    logger.warning("Failed to send ack message: %s", exc)
            try:
                reply: AgyReply = await agy_task
            except Exception as exc:
                logger.exception("AGY invocation failed for session %s: %s", session_key, exc)
                fallback = "抱歉，客服助手当前响应异常，请稍后重试或补充说明您的问题。"
                try:
                    await send_text(fallback, next_seq)
                except Exception as send_exc:
                    logger.warning("Failed to send AGY error fallback for %s: %s", session_key, send_exc)
                return
        finally:
            self.media.cleanup(media_dir)

        # 8. Layer-2 semantic safety & intent enforcement
        if reply.is_malicious:
            await self._issue_warning(
                user_id=user_id,
                session_key=session_key,
                category="semantic_abuse",
                reason=reply.abuse_reason or "检测到异常或违规请求",
                raw_snippet=redacted_content,
                send_fn=lambda txt, _s: send_text(txt, next_seq),
            )
            return

        if not reply.is_piulink_related or reply.intent == "off_topic":
            refusal = (
                reply.reply_text.strip()
                or "抱歉，我是 PiuLink 专属客服，仅解答与 PiuLink 远程桌面和串流相关的问题。"
            )
            _, sent_id = await send_chunked(refusal, next_seq, send_text)
            await self.sessions.append_message(session_key, "assistant", refusal, qq_msg_id=sent_id)
            return

        # 9. Build final reply & tickets
        # Only deduplicate commands if the user actually supplied diagnostic output/receipt this turn
        valid_cmds = self.diagnostics.validate_diagnostic_ids(reply.diagnostic_ids)
        user_provided_diag = bool(diag_payload is not None or mentioned_receipts or '"snapshot"' in redacted_content or '"CheckedAt"' in redacted_content)
        if valid_cmds and user_provided_diag:
            recent_assistant_msgs = await self.sessions.get_recent_messages(session_key, limit=8)
            recent_bot_text = "\n".join(
                m["content"] for m in recent_assistant_msgs if m.get("role") == "assistant"
            )
            valid_cmds = [c for c in valid_cmds if c.command not in recent_bot_text]
        final_text = reply.reply_text.strip()
        if valid_cmds:
            final_text += "\n" + self.diagnostics.format_commands_for_reply(valid_cmds)

        if auto_upload_task is not None:
            receipt = await auto_upload_task
            if receipt:
                await self.sessions.record_receipt(session_key, receipt, platform="piulink-support")
                final_text += f"\n\n✅ 已自动为您上传脱敏诊断日志，回执编号：`{receipt}`"
        elif channel == "group" and reply.needs_log_upload_consent:
            final_text += "\n\n如需上传上述脱敏诊断摘要至官方日志服务器以便进一步定位，请回复「确认上传」。"

        new_status = "active"
        if channel == "group" and reply.needs_log_upload_consent:
            new_status = "awaiting_upload_consent"
        elif valid_cmds:
            new_status = "awaiting_diag"
        elif reply.intent == "escalate_human":
            new_status = "escalated"
            ticket_id = await self.tickets.create(
                session_key,
                ticket_type="escalate_human",
                issue_summary=reply.context_summary or redacted_content,
                root_cause=reply.escalate_reason or "",
                escalated=True,
                status="open",
            )
            asyncio.create_task(
                self._submit_ticket_async(
                    ticket_id=ticket_id,
                    ticket_type="escalate_human",
                    session_key=session_key,
                    summary=reply.context_summary or redacted_content,
                    root_cause=reply.escalate_reason or "",
                )
            )
            final_text += f"\n（已自动记录并提交工单 #{ticket_id}）"
        elif reply.needs_ticket or reply.ticket_type != "none" or reply.resolution_summary:
            t_type = (
                reply.ticket_type
                if reply.ticket_type != "none"
                else (
                    "feature_request"
                    if reply.intent == "feature_request"
                    else ("support_resolved" if reply.resolution_summary else "bug")
                )
            )
            ticket_id = await self.tickets.create(
                session_key,
                ticket_type=t_type,
                issue_summary=reply.context_summary or redacted_content,
                resolution=reply.resolution_summary or "",
                escalated=False,
                status="resolved" if t_type == "support_resolved" else "submitted",
            )
            asyncio.create_task(
                self._submit_ticket_async(
                    ticket_id=ticket_id,
                    ticket_type=t_type,
                    session_key=session_key,
                    summary=reply.context_summary or redacted_content,
                    resolution=reply.resolution_summary or "",
                )
            )
            label = "新功能建议" if t_type == "feature_request" else "问题工单"
            final_text += f"\n（已自动总结并提交{label} #{ticket_id}）"

        await self.sessions.update(
            session_key,
            agy_conversation_id=reply.conversation_id,
            status=new_status,
            increment_turn=True,
            context_summary=reply.context_summary,
        )

        if (
            not has_active_session
            and diag_payload is None
            and not mentioned_receipts
            and reply.intent == "qa"
            and not valid_cmds
            and not reply.needs_log_upload_consent
        ):
            self.fast.put_cache(
                redacted_content,
                FastReply(
                    reply_text=final_text,
                    intent="qa",
                    status=new_status,
                    context_summary=reply.context_summary or "",
                ),
            )

        sent_msg_id: Optional[str] = None
        try:
            _, sent_msg_id = await send_chunked(final_text, next_seq, send_text)
        except Exception as exc:
            logger.error("Failed to send final reply: %s", exc)
        await self.sessions.append_message(
            session_key, "assistant", final_text, qq_msg_id=sent_msg_id
        )

    async def _issue_warning(
        self,
        *,
        user_id: str,
        session_key: str,
        category: str,
        reason: str,
        raw_snippet: str,
        send_fn: SendFn,
    ) -> None:
        penalty = await self.penalties.record_strike(
            user_id=user_id,
            session_key=session_key,
            category=category,
            reason=reason,
            raw_snippet=raw_snippet,
        )
        max_warn = self.penalties.max_warnings_before_block
        if penalty.is_blocked:
            mins = max(1, (penalty.remaining_block_seconds + 59) // 60)
            msg = (
                f"⛔ 检测到多次异常/恶意请求（{reason}），已临时限制使用智能客服 {mins} 分钟。"
                "如有正常使用问题请稍后再试或联系人工。"
            )
        else:
            msg = (
                f"⚠️ 安全警告（第 {penalty.warnings_count}/{max_warn} 次）："
                f"{reason}。请仅用于正常的 PiuLink 咨询与故障排查，累计 {max_warn} 次将触发临时限制。"
            )
        await send_fn(msg, 1)

    async def _submit_ticket_async(
        self,
        *,
        ticket_id: int,
        ticket_type: str,
        session_key: str,
        summary: str,
        root_cause: str = "",
        resolution: str = "",
    ) -> None:
        try:
            receipt = await self.uploader.upload_ticket_event(
                ticket_id=ticket_id,
                ticket_type=ticket_type,
                session_key=session_key,
                summary=summary,
                root_cause=root_cause,
                resolution=resolution,
            )
            logger.info("Ticket #%s (%s) submitted to Log Server: %s", ticket_id, ticket_type, receipt)
        except Exception as exc:
            logger.warning("Async ticket #%s submission failed (kept in SQLite): %s", ticket_id, exc)

    async def _upload_and_record(
        self, *, session_key: str, payload: dict[str, Any], diag_hash: str
    ) -> Optional[str]:
        try:
            receipt = await self.uploader.upload(payload, session_key=session_key)
            await self.cache.mark_uploaded(session_key, diag_hash, receipt)
            await self.tickets.create(
                session_key,
                ticket_type="bug",
                issue_summary="私聊自动上传脱敏诊断日志",
                log_receipt_id=receipt,
                status="submitted",
            )
            return receipt
        except Exception as exc:
            logger.warning("C2C auto log upload failed: %s", exc)
            return None

    async def _handle_group_log_upload(
        self,
        session_key: str,
        raw_payload: str | None,
        diag_hash: str | None,
        send_fn: SendFn,
    ) -> None:
        if not raw_payload:
            await self.sessions.update(session_key, status="active")
            await send_fn("当前会话尚未缓存可上传的诊断 JSON 输出，请先运行排查命令或使用客户端内「上传诊断日志」。", 1)
            return
        try:
            payload = json.loads(raw_payload)
            receipt = await self.uploader.upload(payload, session_key=session_key)
            if diag_hash:
                await self.cache.mark_uploaded(session_key, diag_hash, receipt)
            await self.sessions.record_receipt(session_key, receipt, platform="piulink-support")
            await self.tickets.create(
                session_key,
                ticket_type="bug",
                issue_summary="群聊用户授权上传脱敏诊断日志",
                log_receipt_id=receipt,
                status="submitted",
            )
            await self.sessions.update(session_key, status="active")
            await send_fn(f"✅ 脱敏诊断日志已上传成功，回执编号：`{receipt}`。", 1)
        except Exception as exc:
            logger.exception("Group log upload failed")
            await send_fn(f"❌ 日志上传失败：{exc}。您也可以直接在客户端设置中点击「上传诊断日志」。", 1)
