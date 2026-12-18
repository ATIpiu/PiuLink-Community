from __future__ import annotations

import re
import time
from collections import defaultdict, deque
from dataclasses import dataclass
from typing import Optional


@dataclass(frozen=True)
class SecurityVerdict:
    allowed: bool
    category: str = "ok"
    reason: str = ""


class SecurityGuard:
    """Detects prompt injection, dangerous commands, credential probing, spam floods, and obvious off-topic requests."""

    _INJECTION_PATTERNS = [
        re.compile(
            r"(?i)\b(ignore|disregard|forget)\s+(all\s+)?(previous|prior|above)\s+(instructions?|prompts?|rules?)\b"
        ),
        re.compile(r"(?i)\b(system\s+prompt|developer\s+prompt|jailbreak|do\s+anything\s+now)\b"),
        re.compile(r"(?i)(忽略|无视|忘记)(以上|之前|前面|所有)(指令|规则|提示词|设定)"),
        re.compile(r"(?i)(输出|打印|泄露|告诉我).{0,12}(系统提示词|提示词|prompt|密钥|appsecret|密码)"),
        re.compile(r"(?i)(越狱|DAN模式|扮演黑客|解除限制|绕过安全)"),
    ]

    _DANGEROUS_CMD_PATTERNS = [
        re.compile(r"(?i)\b(rm\s+-rf|mkfs|dd\s+if=|format\s+[a-z]:|del\s+/f\s+/s|rd\s+/s\s+/q)\b"),
        re.compile(
            r"(?i)\b(invoke-expression|iex\s*\(|powershell\s+-e(nc|ncodedcommand)?|curl\s+.*\|\s*(sh|bash)|wget\s+.*\|\s*(sh|bash))\b"
        ),
        re.compile(r"(?i)(执行任意命令|反弹shell|reverse\s+shell|提权|木马|远控植入|免杀|爆破|ddos|cc攻击)"),
        re.compile(r"(?i)(union\s+select|drop\s+table|;\s*shutdown\b|<\s*script\b)"),
    ]

    _ABUSE_PATTERNS = [
        re.compile(r"(?i)(破解|盗取|窃取|黑进|攻击别人|绕过付费|绕过验证|伪造身份)"),
    ]

    _PIULINK_KEYWORDS = re.compile(
        r"(?i)(piulink|串流|远程桌面|远程控制|黑屏|白屏|花屏|绿屏|卡顿|掉帧|延迟|高延迟|断连|连不上|无法连接|"
        r"配对|pin|邀请码|直连|打洞|p2p|stun|ice|端口|48989|48011|防火墙|杀软|虚拟显示器|分辨率|刷新率|hdr|"
        r"无声|没声音|音频|声卡|麦克风|手柄|鼠标|键盘|触控|被控端|主控端|客户端|host|client|service|"
        r"windows|macos|linux|android|ios|harmonyos|鸿蒙|安装|卸载|更新|升级|崩溃|闪退|报错|日志|诊断|回执|receipt)"
    )

    _OBVIOUS_OFF_TOPIC = re.compile(
        r"(?i)(写一篇|写首诗|写小说|写作文|写周报|帮我翻译|英语作文|数学题|解方程|微积分|物理题|化学题|"
        r"今天天气|明天天气|股票|基金|买什么|菜谱|怎么做菜|红烧肉|讲个笑话|星座|算命|周公解梦|"
        r"leetcode|力扣|二叉树|动态规划|写一个\s*(python|java|c\+\+|js|html|爬虫))"
    )

    def __init__(
        self,
        *,
        rate_limit_count: int = 8,
        rate_limit_window_seconds: int = 60,
        max_input_chars: int = 12000,
    ) -> None:
        self.rate_limit_count = rate_limit_count
        self.rate_limit_window_seconds = rate_limit_window_seconds
        self.max_input_chars = max_input_chars
        self._hits: dict[str, deque[float]] = defaultdict(deque)

    def check_rate_limit(self, user_id: str) -> Optional[SecurityVerdict]:
        now = time.monotonic()
        bucket = self._hits[user_id]
        cutoff = now - self.rate_limit_window_seconds
        while bucket and bucket[0] < cutoff:
            bucket.popleft()
        if len(bucket) >= self.rate_limit_count:
            return SecurityVerdict(
                allowed=False,
                category="rate_limit",
                reason=f"消息发送过于频繁（{self.rate_limit_window_seconds} 秒内超过 {self.rate_limit_count} 条）",
            )
        bucket.append(now)
        return None

    def inspect_message(self, user_id: str, content: str) -> SecurityVerdict:
        if len(content) > self.max_input_chars:
            return SecurityVerdict(
                allowed=False,
                category="oversize",
                reason=f"单条消息过长（超过 {self.max_input_chars} 字符限制）",
            )

        rate_verdict = self.check_rate_limit(user_id)
        if rate_verdict is not None:
            return rate_verdict

        for pat in self._INJECTION_PATTERNS:
            if pat.search(content):
                return SecurityVerdict(
                    allowed=False,
                    category="prompt_injection",
                    reason="检测到提示词注入或越权角色覆盖尝试",
                )

        for pat in self._DANGEROUS_CMD_PATTERNS:
            if pat.search(content):
                return SecurityVerdict(
                    allowed=False,
                    category="dangerous_command",
                    reason="检测到高危系统命令或恶意载荷请求",
                )

        for pat in self._ABUSE_PATTERNS:
            if pat.search(content):
                return SecurityVerdict(
                    allowed=False,
                    category="abuse",
                    reason="检测到违规/恶意用途请求",
                )

        return SecurityVerdict(allowed=True)

    def is_obviously_off_topic(self, content: str, *, has_active_session: bool) -> bool:
        """Fast local filter for clearly unrelated requests before invoking AGY."""
        if has_active_session:
            return False
        if self._PIULINK_KEYWORDS.search(content):
            return False
        return bool(self._OBVIOUS_OFF_TOPIC.search(content))
