from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path
from typing import Any, Optional

from piulink_support.bot.media_processor import MediaProcessor
from piulink_support.core.agy_client import AgyReply
from piulink_support.core.fast_responder import FastResponder
from piulink_support.core.pipeline import SupportPipeline
from piulink_support.core.security_guard import SecurityGuard
from piulink_support.diagnostics.log_reader import DiagnosticReport, LogFetchResult, LogReader
from piulink_support.diagnostics.log_uploader import LogUploader
from piulink_support.diagnostics.manager import DiagnosticManager
from piulink_support.storage.cache import DiagnosticCacheStore
from piulink_support.storage.db import Database
from piulink_support.storage.penalties import PenaltyStore
from piulink_support.storage.sessions import SessionManager
from piulink_support.storage.tickets import TicketStore

BASE_DIR = Path(__file__).resolve().parent.parent


class FakeAgyClient:
    def __init__(self) -> None:
        self.calls: list[dict[str, Any]] = []

    async def ask(self, **kwargs: Any) -> AgyReply:
        self.calls.append(kwargs)
        return AgyReply(
            is_piulink_related=True,
            is_malicious=False,
            reply_text="已根据你的日志分析出连接超时原因，请检查被控端防火墙与端口 48989。",
            intent="analyze_diagnostic",
            diagnostic_ids=[],
            needs_log_upload_consent=False,
            conversation_id="conv-1",
            context_summary="已分析诊断日志并给出排查建议",
        )


class FakeLogReader(LogReader):
    def __init__(self, reports_by_id: dict[str, DiagnosticReport]) -> None:
        super().__init__(endpoint="https://example.test/piulink/v1/diagnostics", read_token="tok")
        self.reports_by_id = reports_by_id
        self.fetched_calls: list[list[str]] = []

    async def fetch_by_receipts(
        self,
        receipts: list[str],
        *,
        priority_only: bool = True,
        min_level: Optional[str] = None,
    ) -> LogFetchResult:
        self.fetched_calls.append(list(receipts))
        reports = [self.reports_by_id[r] for r in receipts if r in self.reports_by_id]
        missing = [r for r in receipts if r not in self.reports_by_id]
        return LogFetchResult(reports=reports, missing=missing)


class TestSupportPipeline(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.db = Database(os.path.join(self.tmp.name, "test.db"))
        self.sessions = SessionManager(self.db)
        self.cache = DiagnosticCacheStore(self.db)
        self.penalties = PenaltyStore(self.db, max_warnings_before_block=2)
        self.tickets = TicketStore(self.db)
        self.diagnostics = DiagnosticManager(str(BASE_DIR / "diagnostics.yaml"))
        self.agy = FakeAgyClient()

        self.host_report = DiagnosticReport(
            receipt="1111111111111111111a",
            received_at="2026-12-17T10:00:00Z",
            platform="windows-host",
            version="0.2.318",
            description="pc host",
            total_events=5,
            error_count=1,
            warning_count=0,
            has_crash=False,
            has_connection_failure=True,
            highest_level="error",
            events=[{"time": 1700000001, "code": "connect.failed", "level": "error", "reason": "timeout"}],
        )
        self.phone_report = DiagnosticReport(
            receipt="2222222222222222222b",
            received_at="2026-12-17T10:01:00Z",
            platform="android",
            version="0.2.318",
            description="phone client",
            total_events=6,
            error_count=1,
            warning_count=0,
            has_crash=False,
            has_connection_failure=True,
            highest_level="error",
            events=[{"time": 1700000002, "code": "connect.failed", "level": "error", "reason": "ice_timeout"}],
        )
        self.log_reader = FakeLogReader(
            {
                self.host_report.receipt: self.host_report,
                self.phone_report.receipt: self.phone_report,
            }
        )
        self.pipeline = SupportPipeline(
            db=self.db,
            sessions=self.sessions,
            cache=self.cache,
            penalties=self.penalties,
            tickets=self.tickets,
            agy=self.agy,  # type: ignore[arg-type]
            diagnostics=self.diagnostics,
            uploader=LogUploader("https://example.test/piulink/v1/diagnostics"),
            log_reader=self.log_reader,
            guard=SecurityGuard(),
            fast=FastResponder(),
            media=MediaProcessor(),
            ack_delay_seconds=10.0,
        )

    async def asyncTearDown(self) -> None:
        await self.db.close()
        self.tmp.cleanup()

    async def _send_msg(self, session_key: str, content: str, *, channel: str = "c2c") -> list[str]:
        sent: list[str] = []

        async def send_text(text: str, seq: int) -> Optional[str]:
            sent.append(text)
            return f"msg-{len(sent)}"

        async def send_chunked(text: str, start_seq: int, send_fn: Any) -> tuple[int, Optional[str]]:
            mid = await send_fn(text, start_seq)
            return start_seq + 1, mid

        await self.pipeline.process(
            session_key=session_key,
            channel=channel,
            user_id="user-1",
            content=content,
            attachments=[],
            incoming_msg_id="in-1",
            ref_msg_id=None,
            send_text=send_text,
            send_chunked=send_chunked,
        )
        return sent

    async def test_troubleshooting_goes_to_agy_not_templated_triage(self) -> None:
        sent = await self._send_msg("c2c:u1", "手机连电脑黑屏了")
        self.assertEqual(len(self.agy.calls), 1)
        self.assertTrue(sent)

    async def test_multi_device_receipt_correlation_across_turns(self) -> None:
        # Turn 1: user sends Windows host receipt
        await self._send_msg("c2c:u2", f"这是我电脑端的日志回执 {self.host_report.receipt}")
        self.assertEqual(self.log_reader.fetched_calls[-1], [self.host_report.receipt])
        call1 = self.agy.calls[-1]
        self.assertIn("windows-host", call1["diagnostic_logs_context"])
        self.assertIn("控制端", call1["session_receipts_hint"])

        # Turn 2: user sends Android client receipt -> automatically correlated with Turn 1 host receipt!
        await self._send_msg("c2c:u2", f"补发手机端回执 {self.phone_report.receipt}")
        self.assertEqual(
            self.log_reader.fetched_calls[-1],
            [self.host_report.receipt, self.phone_report.receipt],
        )
        call2 = self.agy.calls[-1]
        self.assertIn("windows-host", call2["diagnostic_logs_context"])
        self.assertIn("android", call2["diagnostic_logs_context"])
        self.assertIn("跨端诊断日志", call2["session_receipts_hint"])

        # Reset clears stored session receipts
        await self._send_msg("c2c:u2", "/reset")
        receipts_after_reset = await self.sessions.get_session_receipts("c2c:u2")
        self.assertEqual(receipts_after_reset, [])

    async def test_duplicate_diagnostic_commands_not_repeated_in_session(self) -> None:
        class _CmdAgy:
            async def ask(self, **kwargs: Any) -> AgyReply:
                return AgyReply(
                    is_piulink_related=True,
                    is_malicious=False,
                    reply_text="请先自检以下状态。",
                    intent="request_diagnostic",
                    diagnostic_ids=["win_host_check"],
                    needs_log_upload_consent=False,
                    conversation_id="conv-dup-1",
                )

        self.pipeline.agy = _CmdAgy()  # type: ignore[assignment]
        sent1 = await self._send_msg("group:G1:u_dup", "被控端连不上", channel="group")
        sent2 = await self._send_msg("group:G1:u_dup", '{"snapshot":{"CheckedAt":"2026"}}', channel="group")
        self.assertIn('piulink-host.exe" check --json', sent1[0])
        self.assertNotIn('piulink-host.exe" check --json', sent2[0])


if __name__ == "__main__":
    unittest.main()
