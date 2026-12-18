from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path

from piulink_support.diagnostics.code_retriever import CodeKnowledgeRetriever


class TestCodeKnowledgeRetriever(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.index_path = Path(self._tmp.name) / "code_index.json"
        sample = {
            "schema": 1,
            "git_commit": "abc1234",
            "generated_at": "2026-12-17T00:00:00Z",
            "entries": [
                {
                    "id": "evt:connect.tls_failed",
                    "kind": "event_code",
                    "platform": "windows-client",
                    "platforms": ["windows-client", "android"],
                    "loc": "apps/windows-client/rust-client/src/settings/logs.rs:120",
                    "title": "connect.tls_failed",
                    "codes": ["connect.tls_failed"],
                    "summary": "诊断事件 `connect.tls_failed` 触发位置：apps/windows-client/rust-client/src/settings/logs.rs:120",
                    "tags": ["connect", "tls", "failed", "certificate"],
                },
                {
                    "id": "err:1",
                    "kind": "error_anchor",
                    "platform": "windows-host",
                    "loc": "crates/piulink-host-core/src/display_topology/super_screen.rs:88",
                    "title": "Failed to isolate selected display exclusively",
                    "codes": [],
                    "summary": "[windows-host] super_screen.rs:88 报错/失败分支：Failed to isolate selected display exclusively",
                    "tags": ["windows-host", "display", "super_screen", "isolate"],
                },
                {
                    "id": "mod:ports",
                    "kind": "module_card",
                    "platform": "windows-host",
                    "loc": "apps/windows-host/src/port.cs",
                    "title": "windows-host/port.cs",
                    "codes": ["48989", "48011"],
                    "summary": "[windows-host] `port.cs`：默认串流端口 48989 与设备证书授权端口 48011",
                    "tags": ["windows-host", "port", "48989", "48011"],
                },
            ],
        }
        self.index_path.write_text(json.dumps(sample, ensure_ascii=False), encoding="utf-8")

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_exact_event_code_and_error_phrase_hit(self) -> None:
        retriever = CodeKnowledgeRetriever(self.index_path, max_results=3, max_chars=950, min_score=4.5)
        self.assertEqual(retriever.entry_count, 3)

        ctx = retriever.format_for_prompt("连接失败", event_codes=["connect.tls_failed"])
        self.assertIn("connect.tls_failed", ctx)
        self.assertLessEqual(len(ctx), 950)

        err_ctx = retriever.format_for_prompt("我启动时报 Failed to isolate selected display exclusively 怎么回事")
        self.assertIn("super_screen.rs:88", err_ctx)

    def test_generic_greeting_injects_zero_tokens(self) -> None:
        retriever = CodeKnowledgeRetriever(self.index_path, max_results=3, max_chars=950, min_score=4.5)
        self.assertEqual(retriever.format_for_prompt("你好在吗"), "")
        self.assertEqual(retriever.format_for_prompt("今天天气不错"), "")

    def test_hot_reload_on_mtime_change(self) -> None:
        retriever = CodeKnowledgeRetriever(self.index_path, max_results=3, max_chars=950, min_score=4.5)
        self.assertEqual(retriever.git_commit, "abc1234")

        updated = json.loads(self.index_path.read_text(encoding="utf-8"))
        updated["git_commit"] = "def5678"
        self.index_path.write_text(json.dumps(updated, ensure_ascii=False), encoding="utf-8")
        # Bump mtime deterministically
        st = self.index_path.stat()
        os.utime(self.index_path, (st.st_atime + 2, st.st_mtime + 2))

        self.assertEqual(retriever.git_commit, "def5678")


if __name__ == "__main__":
    unittest.main()
