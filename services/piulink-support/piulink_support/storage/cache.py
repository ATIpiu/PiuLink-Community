from __future__ import annotations

import hashlib
import time
from typing import Optional

from .db import Database


class DiagnosticCacheStore:
    """Deduplicates and caches diagnostic JSON payloads with TTL expiration."""

    def __init__(self, db: Database, *, ttl_seconds: int = 86400) -> None:
        self.db = db
        self.ttl_seconds = ttl_seconds

    async def cache_diagnostic(
        self, session_key: str, payload_json: str
    ) -> tuple[str, Optional[str]]:
        conn = await self.db.init()
        now = int(time.time())
        expires_at = now + self.ttl_seconds
        payload_hash = hashlib.sha256(payload_json.encode("utf-8")).hexdigest()[:24]

        async with conn.execute(
            """
            SELECT uploaded_receipt FROM diagnostic_cache
            WHERE session_key = ? AND payload_hash = ?
            """,
            (session_key, payload_hash),
        ) as cursor:
            existing = await cursor.fetchone()

        if existing is not None:
            await conn.execute(
                """
                UPDATE diagnostic_cache
                SET expires_at = ?
                WHERE session_key = ? AND payload_hash = ?
                """,
                (expires_at, session_key, payload_hash),
            )
            await conn.commit()
            return payload_hash, existing["uploaded_receipt"]

        await conn.execute(
            """
            INSERT INTO diagnostic_cache (
                session_key, payload_hash, payload_json, uploaded_receipt, created_at, expires_at
            )
            VALUES (?, ?, ?, NULL, ?, ?)
            """,
            (session_key, payload_hash, payload_json, now, expires_at),
        )
        await conn.commit()
        return payload_hash, None

    async def mark_uploaded(self, session_key: str, payload_hash: str, receipt: str) -> None:
        conn = await self.db.init()
        await conn.execute(
            """
            UPDATE diagnostic_cache
            SET uploaded_receipt = ?
            WHERE session_key = ? AND payload_hash = ?
            """,
            (receipt, session_key, payload_hash),
        )
        await conn.commit()

    async def prune_expired(self) -> int:
        conn = await self.db.init()
        now = int(time.time())
        async with conn.execute(
            "DELETE FROM diagnostic_cache WHERE expires_at < ?", (now,)
        ) as cursor:
            deleted = cursor.rowcount or 0
        await conn.commit()
        return int(deleted)
