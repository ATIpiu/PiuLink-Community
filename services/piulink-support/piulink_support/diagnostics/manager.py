from __future__ import annotations

import json
import re
from dataclasses import dataclass
from typing import Any, Optional

import yaml

IPV4_RE = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")
IPV6_RE = re.compile(r"\b(?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}\b")
WIN_PATH_RE = re.compile(r"[A-Za-z]:\\Users\\[^\\\s\"']+", re.IGNORECASE)
UNIX_PATH_RE = re.compile(r"/(?:home|Users)/[^\s/\"']+")
URL_RE = re.compile(r"https?://[^\s\"'<>]+", re.IGNORECASE)
SECRET_KV_RE = re.compile(
    r"(?i)\b(token|password|passwd|secret|pin|pair_?key|auth|cookie|session_?id)\s*([=:])\s*([^\s,;\"']+)"
)
RECEIPT_TOKEN_RE = re.compile(r"(?<![0-9a-fA-F])[0-9a-fA-F]{20}(?![0-9a-fA-F])")
RECEIPT_HINT_RE = re.compile(r"(?i)(回执|receipt|日志编号|诊断编号|诊断日志|编号)")


@dataclass(frozen=True)
class DiagnosticCommand:
    id: str
    title: str
    platform: str
    command: str
    description: str
    read_only: bool = True


class DiagnosticManager:
    def __init__(self, diagnostics_path: str) -> None:
        with open(diagnostics_path, "r", encoding="utf-8") as f:
            raw = yaml.safe_load(f) or {}
        items = raw.get("diagnostics", {}) or {}
        self._commands: dict[str, DiagnosticCommand] = {}
        for diag_id, entry in items.items():
            if not isinstance(entry, dict):
                continue
            self._commands[diag_id] = DiagnosticCommand(
                id=str(diag_id),
                title=str(entry.get("title", diag_id)),
                platform=str(entry.get("platform", "windows")),
                command=str(entry.get("command", "")),
                description=str(entry.get("description", "")),
                read_only=bool(entry.get("read_only", True)),
            )

    def validate_diagnostic_ids(self, ids: list[str]) -> list[DiagnosticCommand]:
        valid: list[DiagnosticCommand] = []
        seen: set[str] = set()
        for diag_id in ids:
            if diag_id in self._commands and diag_id not in seen:
                cmd = self._commands[diag_id]
                if cmd.read_only and cmd.command:
                    valid.append(cmd)
                    seen.add(diag_id)
        return valid

    def format_commands_for_reply(self, cmds: list[DiagnosticCommand]) -> str:
        if not cmds:
            return ""
        is_windows = all(cmd.platform.startswith("windows") for cmd in cmds)
        if is_windows:
            lines = [
                "",
                "在对应 Windows 电脑以管理员身份打开 PowerShell/终端，运行：",
                "```powershell",
            ]
        else:
            lines = [
                "",
                "在对应设备终端运行：",
                "```bash",
            ]
        for cmd in cmds:
            lines.append(f"# {cmd.title}")
            lines.append(cmd.command)
        lines.append("```")
        return "\n".join(lines)

    @staticmethod
    def redact_sensitive_text(text: str) -> str:
        if not text:
            return ""
        scrubbed = URL_RE.sub("[url]", text)
        scrubbed = WIN_PATH_RE.sub(r"C:\\Users\\[user]", scrubbed)
        scrubbed = UNIX_PATH_RE.sub("/home/[user]", scrubbed)
        scrubbed = SECRET_KV_RE.sub(r"\1\2[redacted]", scrubbed)
        scrubbed = IPV4_RE.sub("[ip]", scrubbed)
        scrubbed = IPV6_RE.sub("[ipv6]", scrubbed)
        return scrubbed

    @staticmethod
    def extract_receipts(text: str, *, max_count: int = 8) -> list[str]:
        """Extract up to max_count unique 20-char lowercase hex diagnostic receipts from text."""
        if not text:
            return []
        scrubbed = URL_RE.sub(" ", text)
        has_hint = bool(RECEIPT_HINT_RE.search(scrubbed))
        found: list[str] = []
        seen: set[str] = set()
        for match in RECEIPT_TOKEN_RE.finditer(scrubbed):
            token = match.group(0).lower()
            # Avoid matching pure 20-digit decimal IDs unless receipt context is present
            if token.isdigit() and not has_hint:
                continue
            if token not in seen:
                seen.add(token)
                found.append(token)
                if len(found) >= max_count:
                    break
        # Fallback: handle OCR/copy-pasted 20-char hex receipts with embedded spaces/dashes
        if len(found) < max_count:
            spaced_re = re.compile(r"(?<![0-9a-fA-F])((?:[0-9a-fA-F][\s\-]{0,2}){20})(?![0-9a-fA-F])")
            for match in spaced_re.finditer(scrubbed):
                compact = re.sub(r"[\s\-]+", "", match.group(1)).lower()
                if len(compact) != 20:
                    continue
                # Require at least one hex letter a-f AND one digit to prevent false positives on English words
                if compact.isdigit() or compact.isalpha():
                    continue
                if compact not in seen:
                    seen.add(compact)
                    found.append(compact)
                    if len(found) >= max_count:
                        break
        return found

    @staticmethod
    def extract_json_payload(text: str) -> Optional[dict[str, Any]]:
        stripped = text.strip()
        if not stripped:
            return None
        try:
            parsed = json.loads(stripped)
            if isinstance(parsed, dict):
                return parsed
        except Exception:
            pass
        start = stripped.find("{")
        end = stripped.rfind("}")
        if start != -1 and end > start:
            candidate = stripped[start : end + 1]
            try:
                parsed = json.loads(candidate)
                if isinstance(parsed, dict):
                    return parsed
            except Exception:
                return None
        return None
