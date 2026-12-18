from __future__ import annotations

import json
import time
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx

from piulink_support.diagnostics.log_reader import DiagnosticReport, LogFetchResult, LogReader
from piulink_support.diagnostics.log_uploader import ALLOWED_EVENT_FIELDS, LogUploader
from piulink_support.diagnostics.manager import DiagnosticCommand, DiagnosticManager

BASE_DIR = Path(__file__).resolve().parent.parent


class TestDiagnosticManager(unittest.TestCase):
    def setUp(self) -> None:
        self.mgr = DiagnosticManager(str(BASE_DIR / "diagnostics.yaml"))

    def test_validate_and_format_commands(self) -> None:
        cmds = self.mgr.validate_diagnostic_ids(["win_host_error_logs", "win_client_error_logs", "unknown_id"])
        self.assertEqual([c.id for c in cmds], ["win_host_error_logs", "win_client_error_logs"])
        formatted = self.mgr.format_commands_for_reply(cmds)
        self.assertIn("```powershell", formatted)
        self.assertIn("Select-String", formatted)
        self.assertIn("PowerShell", formatted)

        unix_cmds = [
            DiagnosticCommand(
                id="mac_check",
                title="macOS 状态",
                platform="macos_client",
                command="piulink status --json",
                description="检查状态",
            )
        ]
        unix_formatted = self.mgr.format_commands_for_reply(unix_cmds)
        self.assertIn("```bash", unix_formatted)
        self.assertNotIn("Windows 开始菜单", unix_formatted)

    def test_extract_receipts(self) -> None:
        msg = "电脑端回执 a1b2c3d4e5f67890abcd，手机端 0123456789abcdef1234，链接 https://example.com/112233445566778899aa"
        receipts = self.mgr.extract_receipts(msg)
        self.assertEqual(receipts, ["a1b2c3d4e5f67890abcd", "0123456789abcdef1234"])

        # Pure 20-digit number without receipt hint should NOT match
        self.assertEqual(self.mgr.extract_receipts("订单号 12345678901234567890"), [])
        # Pure 20-digit number WITH receipt hint SHOULD match
        self.assertEqual(
            self.mgr.extract_receipts("我的回执编号是 12345678901234567890"),
            ["12345678901234567890"],
        )

    def test_redact_sensitive_text(self) -> None:
        raw = r"ip 192.168.1.10 path C:\Users\alice\Desktop token=abc12345 url https://secret.example/a"
        redacted = self.mgr.redact_sensitive_text(raw)
        self.assertNotIn("192.168.1.10", redacted)
        self.assertNotIn("alice", redacted)
        self.assertNotIn("abc12345", redacted)
        self.assertNotIn("secret.example", redacted)


class TestLogUploaderAndReader(unittest.IsolatedAsyncioTestCase):
    def test_uploader_strips_unknown_fields_and_prioritizes_errors(self) -> None:
        uploader = LogUploader(endpoint="https://example.test/piulink/v1/diagnostics", max_payload_bytes=16384)
        now = int(time.time())
        # 105 events: 100 info + 5 error, plus unknown top-level and event-level fields
        events = [{"time": now - 200 + i, "code": "app.event", "level": "INFO", "extraField": "bad"} for i in range(100)]
        events.extend(
            [{"time": now - 10 + i, "code": "connect.failed", "level": "ERR", "reason": "timeout"} for i in range(5)]
        )
        raw_payload = {
            "schema": "wrong-type",
            "platform": "harmony",
            "version": "v0.2.318-beta.1",
            "source": "must-be-stripped",
            "sessionRef": "must-be-stripped",
            "description": "line1\x00\x07" + ("x" * 600),
            "events": events,
        }
        env = uploader.build_schema1_envelope(raw_payload)
        self.assertEqual(set(env.keys()), {"schema", "platform", "version", "description", "events"})
        self.assertEqual(env["schema"], 1)
        self.assertEqual(env["platform"], "harmony-client")
        self.assertEqual(env["version"], "0.2.318")
        self.assertLessEqual(len(env["description"]), 500)
        self.assertNotIn("\x00", env["description"])
        self.assertEqual(len(env["events"]), 96)
        # All 5 error events must survive truncation and have normalized level
        err_events = [e for e in env["events"] if e.get("level") == "error"]
        self.assertEqual(len(err_events), 5)
        for ev in env["events"]:
            self.assertTrue(set(ev.keys()).issubset(ALLOWED_EVENT_FIELDS))

    async def test_upload_ticket_event_schema1_compliance(self) -> None:
        uploader = LogUploader(endpoint="https://example.test/piulink/v1/diagnostics")
        captured: dict[str, object] = {}

        def handler(request: httpx.Request) -> httpx.Response:
            captured["body"] = json.loads(request.content.decode("utf-8"))
            return httpx.Response(201, text="a1b2c3d4e5f67890abcd")

        transport = httpx.MockTransport(handler)
        orig_client = httpx.AsyncClient

        def mock_client(*args, **kwargs):
            kwargs["transport"] = transport
            return orig_client(*args, **kwargs)

        with patch("piulink_support.diagnostics.log_uploader.httpx.AsyncClient", side_effect=mock_client):
            receipt = await uploader.upload_ticket_event(
                ticket_id=42,
                ticket_type="bug",
                session_key="c2c:user1",
                summary="黑屏问题",
                root_cause="虚拟显示器未恢复",
            )
        self.assertEqual(receipt, "a1b2c3d4e5f67890abcd")
        body = captured["body"]
        assert isinstance(body, dict)
        self.assertEqual(body["schema"], 1)
        self.assertEqual(body["platform"], "piulink-support")
        self.assertEqual(body["version"], "1.0.0")
        self.assertNotIn("ticketId", body)
        self.assertNotIn("source", body)
        self.assertEqual(body["events"][0]["code"], "support.ticket")
        self.assertEqual(body["events"][0]["level"], "error")
        self.assertEqual(body["events"][0]["value"], 42)

    async def test_log_reader_single_and_batch_and_formatting(self) -> None:
        reader = LogReader(
            endpoint="https://example.test/piulink/v1/diagnostics",
            read_token="tok-secret",
        )
        seen_requests: list[httpx.Request] = []

        def handler(request: httpx.Request) -> httpx.Response:
            seen_requests.append(request)
            assert request.headers.get("Authorization") == "Bearer tok-secret"
            if request.url.path.endswith("/aaaaaaaaaaaaaaaaaaaa"):
                return httpx.Response(
                    200,
                    json={
                        "receipt": "aaaaaaaaaaaaaaaaaaaa",
                        "receivedAt": "2026-12-17T10:00:00Z",
                        "schema": 1,
                        "platform": "windows-host",
                        "version": "0.2.318",
                        "description": "host black screen",
                        "summary": {
                            "totalEvents": 10,
                            "errorCount": 1,
                            "warningCount": 0,
                            "hasCrash": False,
                            "hasConnectionFailure": False,
                            "highestLevel": "error",
                        },
                        "events": [{"time": 1700000001, "code": "display.isolate_failed", "level": "error"}],
                    },
                )
            return httpx.Response(
                200,
                json={
                    "reports": [
                        {
                            "receipt": "aaaaaaaaaaaaaaaaaaaa",
                            "receivedAt": "2026-12-17T10:00:00Z",
                            "schema": 1,
                            "platform": "windows-host",
                            "version": "0.2.318",
                            "description": "host",
                            "summary": {
                                "totalEvents": 10,
                                "errorCount": 1,
                                "warningCount": 0,
                                "hasCrash": False,
                                "hasConnectionFailure": True,
                                "highestLevel": "error",
                            },
                            "events": [{"time": 1700000001, "code": "connect.failed", "level": "error", "reason": "timeout"}],
                        },
                        {
                            "receipt": "bbbbbbbbbbbbbbbbbbbb",
                            "receivedAt": "2026-12-17T10:00:05Z",
                            "schema": 1,
                            "platform": "android",
                            "version": "0.2.318",
                            "description": "phone",
                            "summary": {
                                "totalEvents": 8,
                                "errorCount": 1,
                                "warningCount": 1,
                                "hasCrash": False,
                                "hasConnectionFailure": True,
                                "highestLevel": "error",
                            },
                            "events": [{"time": 1700000002, "code": "connect.failed", "level": "error", "reason": "ice_timeout"}],
                        },
                    ],
                    "missing": [],
                },
            )

        transport = httpx.MockTransport(handler)
        orig_client = httpx.AsyncClient

        def mock_client(*args, **kwargs):
            kwargs["transport"] = transport
            return orig_client(*args, **kwargs)

        with patch("piulink_support.diagnostics.log_reader.httpx.AsyncClient", side_effect=mock_client):
            single = await reader.fetch_by_receipts(["aaaaaaaaaaaaaaaaaaaa"])
            self.assertEqual(len(single.reports), 1)
            ctx1, hint1 = reader.format_reports_for_prompt(single)
            self.assertIn("display.isolate_failed", ctx1)
            self.assertIn("控制端", hint1)

            batch = await reader.fetch_by_receipts(["aaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbb"])
            self.assertEqual(len(batch.reports), 2)
            ctx2, hint2 = reader.format_reports_for_prompt(batch)
            self.assertIn("windows-host", ctx2)
            self.assertIn("android", ctx2)
            self.assertIn("跨端诊断日志", hint2)
            self.assertIn("receipts=aaaaaaaaaaaaaaaaaaaa%2Cbbbbbbbbbbbbbbbbbbbb", str(seen_requests[1].url))


if __name__ == "__main__":
    unittest.main()
