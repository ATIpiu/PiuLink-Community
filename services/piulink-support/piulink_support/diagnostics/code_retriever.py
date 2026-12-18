from __future__ import annotations

import json
import logging
import math
import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Optional

logger = logging.getLogger("piulink.code_retriever")

_ASCII_TOKEN_RE = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{1,40}")
_CJK_SPAN_RE = re.compile(r"[\u4e00-\u9fff]{2,}")
_HEX_CODE_RE = re.compile(r"\b0x[0-9a-fA-F]{6,8}\b")
_OS_ERR_RE = re.compile(r"\bos error \d+\b", re.IGNORECASE)
_EVENT_CODE_RE = re.compile(r"\b[a-z][a-z0-9_]*\.[a-z0-9_.-]{2,32}\b")

_PLATFORM_HINTS: dict[str, tuple[str, ...]] = {
    "windows-host": ("被控端", "windows", "win10", "win11", "dxgi", "超级屏", "虚拟显示器", "piulink-host", "piulinkruststream", "0x8007"),
    "windows-client": ("主控端", "windows", "win10", "win11", "piulink.exe", "播放器", "player", "os error 997"),
    "android": ("android", "安卓", "手机", "平板", "apk", "触控板", "limelight"),
    "ios-client": ("ios", "iphone", "ipad", "ipa"),
    "macos-client": ("macos", "mac", "macbook", "dmg", "videotoolbox", "tcc"),
    "linux-host": ("linux", "ubuntu", "debian", "wayland", "x11", "deb"),
    "linux-client": ("linux", "ubuntu", "debian", "gtk", "deb"),
    "harmony-client": ("harmony", "harmonyos", "鸿蒙", "hap"),
    "diagnostics-server": ("400", "上传日志", "诊断日志", "invalid_payload", "回执", "receipt"),
    "rendezvous-server": ("打洞", "p2p", "stun", "ice", "邀请", "rendezvous", "8443"),
}

_STOP_TOKENS = {
    "piulink", "一下", "怎么", "什么", "为什么", "不能", "无法", "问题", "一下吗", "请问", "你好", "您好",
    "the", "and", "for", "with", "this", "that", "from", "have", "error",
}


@dataclass(frozen=True)
class CodeHit:
    entry_id: str
    kind: str
    platform: str
    loc: str
    summary: str
    score: float


def _tokenize(text: str) -> set[str]:
    lowered = text.lower()
    tokens: set[str] = set()
    for m in _ASCII_TOKEN_RE.finditer(lowered):
        tok = m.group(0).strip("._-")
        if len(tok) >= 2 and tok not in _STOP_TOKENS:
            tokens.add(tok)
            if "." in tok or "_" in tok or "-" in tok:
                for sub in re.split(r"[._-]+", tok):
                    if len(sub) >= 3 and sub not in _STOP_TOKENS:
                        tokens.add(sub)
    for m in _CJK_SPAN_RE.finditer(lowered):
        span = m.group(0)
        if len(span) <= 4:
            if span not in _STOP_TOKENS:
                tokens.add(span)
        for i in range(len(span) - 1):
            bg = span[i : i + 2]
            if bg not in _STOP_TOKENS:
                tokens.add(bg)
    return tokens


def _infer_platforms(text: str, explicit_platforms: Iterable[str] = ()) -> set[str]:
    found = {p.lower() for p in explicit_platforms if p}
    lowered = text.lower()
    for platform, hints in _PLATFORM_HINTS.items():
        if any(h in lowered for h in hints):
            found.add(platform)
    return found


class CodeKnowledgeRetriever:
    """Zero-token local retriever over compact code_index.json with mtime hot-reload and strict char budget."""

    def __init__(
        self,
        index_path: str | Path,
        *,
        max_results: int = 3,
        max_chars: int = 950,
        min_score: float = 4.5,
    ) -> None:
        self.index_path = Path(index_path)
        self.max_results = max(1, max_results)
        self.max_chars = max(200, max_chars)
        self.min_score = float(min_score)

        self._mtime: float = -1.0
        self._git_commit: str = ""
        self._entries: list[dict[str, Any]] = []
        self._entry_tokens: list[set[str]] = []
        self._idf: dict[str, float] = {}
        self._load_if_changed()

    @property
    def entry_count(self) -> int:
        self._load_if_changed()
        return len(self._entries)

    @property
    def git_commit(self) -> str:
        self._load_if_changed()
        return self._git_commit

    def _load_if_changed(self) -> None:
        if not self.index_path.is_file():
            self._entries = []
            self._entry_tokens = []
            self._idf = {}
            self._mtime = -1.0
            return
        try:
            mtime = os.path.getmtime(self.index_path)
        except OSError:
            return
        if mtime == self._mtime and self._entries:
            return

        try:
            raw = json.loads(self.index_path.read_text(encoding="utf-8"))
        except Exception as exc:
            logger.warning("Failed to load code index %s: %s", self.index_path, exc)
            return

        entries = raw.get("entries") or []
        if not isinstance(entries, list):
            return

        doc_freq: dict[str, int] = {}
        entry_tokens: list[set[str]] = []
        valid_entries: list[dict[str, Any]] = []

        for item in entries:
            if not isinstance(item, dict) or not item.get("summary"):
                continue
            valid_entries.append(item)
            bag = _tokenize(
                " ".join(
                    [
                        str(item.get("title", "")),
                        str(item.get("loc", "")),
                        str(item.get("summary", "")),
                        " ".join(str(t) for t in (item.get("tags") or [])),
                        " ".join(str(c) for c in (item.get("codes") or [])),
                    ]
                )
            )
            entry_tokens.append(bag)
            for tok in bag:
                doc_freq[tok] = doc_freq.get(tok, 0) + 1

        n_docs = max(1, len(valid_entries))
        idf = {tok: math.log((n_docs + 1.0) / (df + 1.0)) + 1.0 for tok, df in doc_freq.items()}

        self._entries = valid_entries
        self._entry_tokens = entry_tokens
        self._idf = idf
        self._git_commit = str(raw.get("git_commit") or "")
        self._mtime = mtime
        logger.info(
            "Loaded code knowledge index (%d entries, commit=%s) from %s",
            len(valid_entries),
            self._git_commit or "unknown",
            self.index_path,
        )

    def search(
        self,
        query: str,
        *,
        event_codes: Iterable[str] = (),
        platforms: Iterable[str] = (),
        max_results: Optional[int] = None,
    ) -> list[CodeHit]:
        self._load_if_changed()
        if not self._entries:
            return []

        q_text = (query or "").strip()
        explicit_codes = {c.strip().lower() for c in event_codes if c and c.strip()}
        if not q_text and not explicit_codes:
            return []

        lowered_q = q_text.lower()
        extracted_codes = set(explicit_codes)
        extracted_codes.update(m.group(0).lower() for m in _HEX_CODE_RE.finditer(q_text))
        extracted_codes.update(m.group(0).lower() for m in _OS_ERR_RE.finditer(q_text))
        extracted_codes.update(m.group(0).lower() for m in _EVENT_CODE_RE.finditer(lowered_q))

        q_tokens = _tokenize(q_text)
        target_platforms = _infer_platforms(q_text, platforms)

        scored: list[CodeHit] = []
        for item, bag in zip(self._entries, self._entry_tokens):
            score = 0.0
            entry_codes = {str(c).lower() for c in (item.get("codes") or [])}
            entry_title_l = str(item.get("title") or "").lower()
            entry_kind = str(item.get("kind") or "")

            # 1. Exact diagnostic event code or error code hit (highest precision)
            exact_code_hits = extracted_codes & entry_codes
            if exact_code_hits:
                score += 24.0 * len(exact_code_hits)

            # 2. Exact error phrase containment (e.g. user pasted a real error message)
            if entry_kind == "error_anchor" and len(entry_title_l) >= 14 and entry_title_l in lowered_q:
                score += 22.0

            # 3. IDF-weighted token overlap
            overlap = q_tokens & bag
            if overlap:
                score += sum(self._idf.get(tok, 1.0) for tok in overlap)

            if score <= 0.0:
                continue

            # 4. Platform alignment bonus (only when there is already a lexical/code match)
            item_platforms = {str(item.get("platform") or "").lower()}
            for p in item.get("platforms") or []:
                item_platforms.add(str(p).lower())
            if target_platforms and (target_platforms & item_platforms):
                score += 2.5

            if score >= self.min_score:
                scored.append(
                    CodeHit(
                        entry_id=str(item.get("id") or ""),
                        kind=entry_kind,
                        platform=str(item.get("platform") or "multi"),
                        loc=str(item.get("loc") or ""),
                        summary=str(item.get("summary") or ""),
                        score=round(score, 2),
                    )
                )

        scored.sort(key=lambda h: h.score, reverse=True)
        limit = max_results or self.max_results
        return scored[:limit]

    def format_for_prompt(
        self,
        query: str,
        *,
        event_codes: Iterable[str] = (),
        platforms: Iterable[str] = (),
    ) -> str:
        hits = self.search(query, event_codes=event_codes, platforms=platforms)
        if not hits:
            return ""

        lines: list[str] = []
        used = 0
        for hit in hits:
            line = f"- {hit.summary}"
            if used + len(line) + 1 > self.max_chars:
                remaining = self.max_chars - used - 2
                if remaining > 40:
                    lines.append(line[:remaining] + "…")
                break
            lines.append(line)
            used += len(line) + 1
        return "\n".join(lines)
