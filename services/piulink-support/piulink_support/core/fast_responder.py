from __future__ import annotations

import re
import time
from dataclasses import dataclass
from typing import Optional


@dataclass(frozen=True)
class FastReply:
    reply_text: str
    intent: str = "qa"
    status: str = "active"
    context_summary: str = ""


class FastResponder:
    """Zero-latency (<10ms) responder for pure greetings, pure factual FAQs, and exact-match QA cache.

    IMPORTANT: Troubleshooting symptoms (black screen, connection failure, no audio, stutter, P2P, etc.)
    are intentionally NOT intercepted here so AGY can give tailored, natural, non-templated answers.
    """

    _GREETINGS = {"你好", "您好", "hi", "hello", "在吗", "在不在", "有人吗", "哈喽", "嗨"}

    _PORT_RE = re.compile(
        r"(?i)^(piulink\s*)?(的)?(默认)?(端口(是多少|是什么|号是多少)?|用?什么端口|哪个端口|port)[？?。!！]*$"
    )
    _PIN_RE = re.compile(r"(?i)^(piulink\s*)?(有?pin码吗|4位pin|配对码是什么|怎么看pin码|pin码在哪)[？?。!！]*$")
    _DOWNLOAD_RE = re.compile(r"(?i)^(piulink\s*)?(怎么下载|下载地址|官网地址?|安装包在哪|在哪下载|github地址?)[？?。!！]*$")
    _HARMONY_RE = re.compile(r"(?i)^(piulink\s*)?(支持鸿蒙吗|有鸿蒙版吗|支持harmonyos吗|鸿蒙怎么下载)[？?。!！]*$")

    def __init__(self, cache_ttl_seconds: int = 1800) -> None:
        self.cache_ttl_seconds = cache_ttl_seconds
        self._qa_cache: dict[str, tuple[float, FastReply]] = {}

    def match_instant(
        self,
        content: str,
        *,
        has_active_session: bool,
        has_json_payload: bool,
        has_receipts: bool = False,
    ) -> Optional[FastReply]:
        text = content.strip()
        lower = text.lower()

        if has_json_payload or has_receipts:
            return None

        if lower in self._GREETINGS:
            return FastReply(
                reply_text="你好！我是 PiuLink 智能客服，有什么可以帮你的？直接说遇到的问题或想了解的功能就行。",
                intent="qa",
                context_summary="用户打招呼",
            )

        # Pure deterministic factual lookups on fresh short messages only
        if not has_active_session and len(text) <= 28:
            if self._PORT_RE.match(text):
                return FastReply(
                    reply_text=(
                        "PiuLink 默认端口：\n"
                        "- 串流基础端口：`48989`（Windows 被控端可用 `piulink-host set-port <新端口>` 修改）\n"
                        "- 设备证书授权端口：TCP `48011`"
                    ),
                    intent="qa",
                    context_summary="已解答默认端口 48989 与 48011",
                )

            if self._PIN_RE.match(text):
                return FastReply(
                    reply_text=(
                        "PiuLink 没有 PIN 码机制。连接时直接在控制端输入**主机连接密码**，"
                        "或者在被控端弹窗点击「允许本次」即可完成授权。"
                    ),
                    intent="qa",
                    context_summary="已说明无PIN码，使用主机连接密码或弹窗授权",
                )

            if self._DOWNLOAD_RE.match(text):
                return FastReply(
                    reply_text=(
                        "可以在官网下载（CDN 加速 + SHA-256 校验）：https://blog.atipiu.org/piulink/#downloads\n"
                        "或 GitHub Releases：https://github.com/ATIpiu/PiuLink-Community/releases\n"
                        "支持 Windows / macOS / Linux / Android / iOS / HarmonyOS 六端。"
                    ),
                    intent="qa",
                    context_summary="已提供官网与 GitHub 下载入口",
                )

            if self._HARMONY_RE.match(text):
                return FastReply(
                    reply_text=(
                        "支持的！PiuLink 已提供鸿蒙原生版（HarmonyOS `.hap` 安装包），"
                        "可在官网（https://blog.atipiu.org/piulink/#downloads）或 GitHub Releases 下载。"
                    ),
                    intent="qa",
                    context_summary="已确认支持 HarmonyOS 鸿蒙原生版",
                )

        # Exact-match QA cache for fresh single-turn queries
        if not has_active_session:
            cached = self._qa_cache.get(lower)
            if cached is not None:
                ts, reply = cached
                if (time.monotonic() - ts) < self.cache_ttl_seconds:
                    return reply
                self._qa_cache.pop(lower, None)

        return None

    def put_cache(self, content: str, reply: FastReply) -> None:
        key = content.strip().lower()
        if len(key) <= 120:
            if len(self._qa_cache) >= 256:
                oldest = next(iter(self._qa_cache))
                self._qa_cache.pop(oldest, None)
            self._qa_cache[key] = (time.monotonic(), reply)
