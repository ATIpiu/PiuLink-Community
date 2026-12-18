from __future__ import annotations

import json
import re
import time
from typing import Any

import httpx

ALLOWED_PLATFORMS = frozenset(
    {
        "android",
        "ios",
        "windows-host",
        "windows-client",
        "macos-client",
        "macos-host",
        "linux-host",
        "linux-client",
        "harmony-client",
        "web",
        "piulink-support",
    }
)

ALLOWED_EVENT_FIELDS = frozenset(
    {
        "time",
        "code",
        "level",
        "reason",
        "symbol",
        "value",
        "port",
        "status",
        "elapsedMs",
        "build",
    }
)

ALLOWED_LEVELS = frozenset({"debug", "info", "warning", "error"})
SEMVER_RE = re.compile(r"^v?(\d+\.\d+\.\d+)(?:[-+].*)?$")
CTRL_CHAR_RE = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]")

MAX_DESCRIPTION_RUNES = 500
MAX_EVENTS = 96


def _clean_description(text: str, limit: int = MAX_DESCRIPTION_RUNES) -> str:
    cleaned = CTRL_CHAR_RE.sub(" ", text or "").strip()
    if len(cleaned) > limit:
        cleaned = cleaned[:limit]
    return cleaned


def _normalize_version(raw: Any) -> str:
    if isinstance(raw, str):
        m = SEMVER_RE.match(raw.strip())
        if m:
            return m.group(1)
    return "1.0.0"


def _normalize_platform(raw: Any) -> str:
    if isinstance(raw, str):
        val = raw.strip().lower()
        if val in {"harmony", "harmonyos"}:
            return "harmony-client"
        if val in ALLOWED_PLATFORMS:
            return val
    return "piulink-support"


def _normalize_level(raw: Any) -> str:
    val = str(raw or "").strip().lower()
    if val in {"err", "error", "fatal", "critical"}:
        return "error"
    if val in {"warn", "warning"}:
        return "warning"
    if val in {"debug", "trace"}:
        return "debug"
    return "info"


def _is_priority_event(ev: dict[str, Any]) -> bool:
    level = str(ev.get("level", "")).lower()
    code = str(ev.get("code", "")).lower()
    if level in {"error", "warning"}:
        return True
    if any(k in code for k in ("error", "fail", "crash", "timeout", "denied", "rejected")):
        return True
    return False


def _sanitize_events(raw_events: Any) -> list[dict[str, Any]]:
    if not isinstance(raw_events, list):
        return []
    now = int(time.time())
    sanitized: list[dict[str, Any]] = []
    for item in raw_events:
        if not isinstance(item, dict):
            continue
        code = str(item.get("code", "")).strip()
        if not code:
            continue
        ev: dict[str, Any] = {}
        for k, v in item.items():
            if k not in ALLOWED_EVENT_FIELDS or v is None:
                continue
            if k == "time":
                try:
                    t = int(v)
                    ev["time"] = t if t > 0 else now
                except Exception:
                    ev["time"] = now
            elif k == "level":
                ev["level"] = _normalize_level(v)
            else:
                ev[k] = v
        ev.setdefault("time", now)
        ev["code"] = code
        if "level" in ev and ev["level"] not in ALLOWED_LEVELS:
            ev["level"] = "info"
        sanitized.append(ev)

    if len(sanitized) > MAX_EVENTS:
        # Preserve ERROR/WARN/failure events first, then fill with most recent other events
        priority = [e for e in sanitized if _is_priority_event(e)]
        normal = [e for e in sanitized if not _is_priority_event(e)]
        if len(priority) >= MAX_EVENTS:
            sanitized = priority[-MAX_EVENTS:]
        else:
            keep_normal = MAX_EVENTS - len(priority)
            kept_ids = {id(e) for e in priority} | {id(e) for e in normal[-keep_normal:]}
            sanitized = [e for e in sanitized if id(e) in kept_ids]
    return sanitized


class LogUploader:
    """Uploads strictly schema-1 compliant anonymized diagnostic reports to /piulink/v1/diagnostics."""

    def __init__(
        self,
        endpoint: str,
        timeout_seconds: float = 18.0,
        max_payload_bytes: int = 16384,
        verify_tls: bool = True,
    ) -> None:
        self.endpoint = endpoint.rstrip("/")
        self.timeout_seconds = timeout_seconds
        self.max_payload_bytes = max_payload_bytes
        self.verify_tls = verify_tls

    def build_schema1_envelope(
        self,
        payload: dict[str, Any],
        *,
        summary: str = "",
        default_code: str = "support.ticket",
        default_level: str = "info",
    ) -> dict[str, Any]:
        """Normalize any diagnostic dict into a strict schema-1 payload accepted by DisallowUnknownFields()."""
        now = int(time.time())
        events = _sanitize_events(payload.get("events"))
        platform = _normalize_platform(payload.get("platform"))
        version = _normalize_version(payload.get("version"))

        desc_parts: list[str] = []
        if summary:
            desc_parts.append(summary)
        elif isinstance(payload.get("description"), str) and payload["description"].strip():
            desc_parts.append(payload["description"].strip())
        elif not events:
            # Summarize key fields from CLI JSON (e.g. check/diagnose output) without leaking unknown fields
            compact = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
            desc_parts.append(compact[:460])

        description = _clean_description(" | ".join(desc_parts))

        if not events:
            events = [
                {
                    "time": now,
                    "code": default_code,
                    "level": _normalize_level(default_level),
                }
            ]

        envelope: dict[str, Any] = {
            "schema": 1,
            "platform": platform,
            "version": version,
            "events": events,
        }
        if description:
            envelope["description"] = description

        return self._fit_byte_budget(envelope)

    def _fit_byte_budget(self, envelope: dict[str, Any]) -> dict[str, Any]:
        raw = json.dumps(envelope, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        if len(raw) <= self.max_payload_bytes:
            return envelope

        # Drop oldest non-priority events first, then oldest priority events if still over budget
        events = list(envelope["events"])
        while len(events) > 1:
            non_prio_idx = next(
                (i for i, e in enumerate(events) if not _is_priority_event(e)), None
            )
            drop_idx = non_prio_idx if non_prio_idx is not None else 0
            events.pop(drop_idx)
            envelope["events"] = events
            raw = json.dumps(envelope, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
            if len(raw) <= self.max_payload_bytes:
                return envelope

        # If still over budget, trim description
        if "description" in envelope:
            envelope["description"] = _clean_description(envelope["description"], limit=200)
        return envelope

    async def upload(
        self,
        payload: dict[str, Any],
        *,
        session_key: str = "",
        summary: str = "",
    ) -> str:
        _ = session_key  # Never injected as unknown top-level field (server rejects unknown fields)
        envelope = self.build_schema1_envelope(payload, summary=summary)
        raw = json.dumps(envelope, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        if len(raw) > self.max_payload_bytes:
            raise ValueError(
                f"Diagnostic payload exceeds {self.max_payload_bytes} bytes ({len(raw)} bytes)."
            )

        async with httpx.AsyncClient(
            timeout=self.timeout_seconds,
            trust_env=False,
            verify=self.verify_tls,
        ) as client:
            resp = await client.post(
                self.endpoint,
                content=raw,
                headers={
                    "Content-Type": "application/json",
                    "X-PiuLink-Peer": "127.0.0.1",
                },
            )
            resp.raise_for_status()
            text = resp.text.strip()
            try:
                body = resp.json()
            except Exception:
                body = None
            if isinstance(body, dict):
                receipt = body.get("receipt") or body.get("id") or body.get("ticketId")
                if receipt and str(receipt).strip():
                    return str(receipt).strip()
            if re.fullmatch(r"[0-9a-fA-F]{16,64}", text):
                return text
            raise ValueError(
                f"Diagnostic server returned invalid receipt response (HTTP {resp.status_code})."
            )

    async def upload_ticket_event(
        self,
        *,
        ticket_id: int,
        ticket_type: str,
        session_key: str,
        summary: str,
        root_cause: str = "",
        resolution: str = "",
    ) -> str:
        """Submit strictly schema-1 compliant anonymized support ticket event to Log Server."""
        parts = [f"[ticket#{ticket_id}][{ticket_type}] {summary.strip()}"]
        if root_cause.strip():
            parts.append(f"rc={root_cause.strip()[:120]}")
        if resolution.strip():
            parts.append(f"res={resolution.strip()[:120]}")
        description = _clean_description(" | ".join(parts))

        level = "error" if ticket_type in {"bug", "escalate_human"} else "info"
        payload: dict[str, Any] = {
            "schema": 1,
            "platform": "piulink-support",
            "version": "1.0.0",
            "description": description,
            "events": [
                {
                    "time": int(time.time()),
                    "code": "support.ticket",
                    "level": level,
                    "value": int(ticket_id),
                }
            ],
        }
        return await self.upload(payload, session_key=session_key)
