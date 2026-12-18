from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from typing import Any, Optional

from piulink_support.bot.media_processor import MediaProcessor
from piulink_support.core.agy_client import AgyReply
from piulink_support.core.fast_responder import FastResponder
from piulink_support.core.pipeline import SupportPipeline
from piulink_support.core.security_guard import SecurityGuard
from piulink_support.diagnostics.log_uploader import LogUploader
from piulink_support.diagnostics.manager import DiagnosticManager
from piulink_support.storage.cache import DiagnosticCacheStore
from piulink_support.storage.db import Database
from piulink_support.storage.penalties import PenaltyStore
from piulink_support.storage.sessions import SessionManager
from piulink_support.storage.tickets import TicketStore


class _FakeAgy:
    def __init__(self) -> None:
        self.calls: list[dict[str, Any]] = []

    async def ask(self, **kwargs: Any) -> AgyReply:
        self.calls.append(kwargs)
        return AgyReply(
            is_piulink_related=True,
            is_malicious=False,
            reply_text="已结合上下文完成分析。",
            intent="qa",
            diagnostic_ids=[],
            needs_log_upload_consent=False,
            conversation_id=kwargs.get("conversation_id") or "conv-user-a",
            context_summary="用户A的串流排查会话",
        )


class TestAdminInterventionAndPassiveContext(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        root = Path(self._tmp.name)
        self.db = Database(str(root / "support.db"))
        self.sessions = SessionManager(self.db)
        self.agy = _FakeAgy()
        diag_path = Path(__file__).resolve().parents[1] / "diagnostics.yaml"
        self.pipeline = SupportPipeline(
            db=self.db,
            sessions=self.sessions,
            cache=DiagnosticCacheStore(self.db),
            penalties=PenaltyStore(self.db),
            tickets=TicketStore(self.db),
            agy=self.agy,  # type: ignore[arg-type]
            diagnostics=DiagnosticManager(str(diag_path)),
            uploader=LogUploader("https://example.invalid/piulink/v1/diagnostics"),
            guard=SecurityGuard(),
            fast=FastResponder(),
            media=MediaProcessor(),
            admin_bind_code="secret-bind-123",
            admin_label="1522760512",
            ack_delay_seconds=30.0,
        )

    async def asyncTearDown(self) -> None:
        await self.db.close()
        self._tmp.cleanup()

    async def test_admin_bind_and_intervene_into_other_user_session(self) -> None:
        sent: list[str] = []

        async def send_text(text: str, seq: int) -> Optional[str]:
            sent.append(text)
            return f"bot-msg-{len(sent)}"

        async def send_chunked(text: str, seq: int, fn: Any) -> tuple[int, Optional[str]]:
            mid = await fn(text, seq)
            return seq + 1, mid

        # 1. User A asks a question in group
        await self.pipeline.process(
            session_key="group:G1:USER_A",
            channel="group",
            user_id="USER_A",
            content="我的被控端连不上，显示超时",
            attachments=[],
            incoming_msg_id="u-msg-1",
            ref_msg_id=None,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        bot_reply_id = "bot-msg-1"

        # 2. Admin binds via /bind-admin
        await self.pipeline.process(
            session_key="group:G1:ADMIN_OPENID",
            channel="group",
            user_id="ADMIN_OPENID",
            content="/bind-admin secret-bind-123",
            attachments=[],
            incoming_msg_id="adm-bind-1",
            ref_msg_id=None,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        self.assertTrue(await self.pipeline.is_admin("ADMIN_OPENID"))

        # 3. Admin quotes bot's reply to User A -> resolves to USER_A's session!
        eff_key = await self.pipeline.resolve_effective_session_key(
            default_session_key="group:G1:ADMIN_OPENID",
            user_id="ADMIN_OPENID",
            ref_msg_id=bot_reply_id,
        )
        self.assertEqual(eff_key, "group:G1:USER_A")

        await self.pipeline.process(
            session_key="group:G1:ADMIN_OPENID",
            channel="group",
            user_id="ADMIN_OPENID",
            content="这个用户其实是校园网对称NAT，让他试试Tailscale",
            attachments=[],
            incoming_msg_id="adm-msg-1",
            ref_msg_id=bot_reply_id,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        self.assertEqual(len(self.agy.calls), 2)
        second_call = self.agy.calls[1]
        self.assertEqual(second_call["conversation_id"], "conv-user-a")
        self.assertIn("1522760512", second_call["prompt"])
        self.assertIn("校园网对称NAT", second_call["prompt"])

        # 4. Admin /note silently appends context without invoking AGY
        await self.pipeline.process(
            session_key="group:G1:ADMIN_OPENID",
            channel="group",
            user_id="ADMIN_OPENID",
            content="/note 他用的是0.2.318预览版",
            attachments=[],
            incoming_msg_id="adm-note-1",
            ref_msg_id=bot_reply_id,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        self.assertEqual(len(self.agy.calls), 2)
        self.assertIn("已将该备注写入", sent[-1])

        # 5. Admin intervenes by @mentioning USER_A directly (without quoting)
        await self.pipeline.process(
            session_key="group:G1:ADMIN_OPENID",
            channel="group",
            user_id="ADMIN_OPENID",
            content="给他找下为什么服务没启动",
            attachments=[],
            incoming_msg_id="adm-msg-2",
            ref_msg_id=None,
            mentioned_user_ids=["USER_A"],
            send_text=send_text,
            send_chunked=send_chunked,
        )
        self.assertEqual(len(self.agy.calls), 3)
        self.assertEqual(self.agy.calls[2]["conversation_id"], "conv-user-a")
        self.assertIn("1522760512", self.agy.calls[2]["prompt"])

    async def test_passive_group_messages_injected_when_user_mentions_bot(self) -> None:
        sent: list[str] = []

        async def send_text(text: str, seq: int) -> Optional[str]:
            sent.append(text)
            return f"bot-msg-{len(sent)}"

        async def send_chunked(text: str, seq: int, fn: Any) -> tuple[int, Optional[str]]:
            mid = await fn(text, seq)
            return seq + 1, mid

        # User B sends non-@ messages in group before @ing bot
        await self.pipeline.record_passive_group_message(
            group_id="G1",
            user_id="USER_B",
            content="我刚升级了 Win11 24H2，装完 PiuLink 后服务起不来",
            attachments=[],
            qq_msg_id="p-msg-1",
        )
        await self.pipeline.record_passive_group_message(
            group_id="G1",
            user_id="USER_B",
            content="事件查看器里看到报错 0x80070643",
            attachments=[],
            qq_msg_id="p-msg-2",
        )

        # Now User B @s the bot with a short question
        await self.pipeline.process(
            session_key="group:G1:USER_B",
            channel="group",
            user_id="USER_B",
            content="大佬这个怎么解决",
            attachments=[],
            incoming_msg_id="u-msg-b1",
            ref_msg_id=None,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        self.assertEqual(len(self.agy.calls), 1)
        passive_ctx = self.agy.calls[0]["passive_context"]
        self.assertIn("Win11 24H2", passive_ctx)
        self.assertIn("0x80070643", passive_ctx)
        self.assertLessEqual(len(passive_ctx), 600)


if __name__ == "__main__":
    unittest.main()
