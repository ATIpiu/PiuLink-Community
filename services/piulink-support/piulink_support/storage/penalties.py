from __future__ import annotations

import time
from dataclasses import dataclass

from .db import Database


@dataclass
class PenaltyStatus:
    user_id: str
    warnings_count: int
    blocked_until: int
    is_blocked: bool
    remaining_block_seconds: int


class PenaltyStore:
    """Tracks user security warnings, cooldown blocks, and audit events."""

    def __init__(
        self,
        db: Database,
        *,
        warning_decay_seconds: int = 86400,
        block_duration_seconds: int = 900,
        max_warnings_before_block: int = 3,
    ) -> None:
        self.db = db
        self.warning_decay_seconds = warning_decay_seconds
        self.block_duration_seconds = block_duration_seconds
        self.max_warnings_before_block = max_warnings_before_block

    async def get_status(self, user_id: str) -> PenaltyStatus:
        conn = await self.db.init()
        now = int(time.time())
        async with conn.execute(
            "SELECT * FROM user_penalties WHERE user_id = ?", (user_id,)
        ) as cursor:
            row = await cursor.fetchone()
        if row is None:
            return PenaltyStatus(user_id, 0, 0, False, 0)

        warnings_count = int(row["warnings_count"])
        last_warn = int(row["last_warning_at"])
        blocked_until = int(row["blocked_until"])

        if warnings_count > 0 and last_warn > 0 and (now - last_warn) > self.warning_decay_seconds:
            warnings_count = 0
            blocked_until = 0
            await conn.execute(
                "UPDATE user_penalties SET warnings_count = 0, blocked_until = 0 WHERE user_id = ?",
                (user_id,),
            )
            await conn.commit()

        remaining = max(0, blocked_until - now)
        return PenaltyStatus(
            user_id=user_id,
            warnings_count=warnings_count,
            blocked_until=blocked_until,
            is_blocked=remaining > 0,
            remaining_block_seconds=remaining,
        )

    async def record_strike(
        self,
        *,
        user_id: str,
        session_key: str,
        category: str,
        reason: str,
        raw_snippet: str,
    ) -> PenaltyStatus:
        conn = await self.db.init()
        now = int(time.time())
        current = await self.get_status(user_id)
        new_warnings = current.warnings_count + 1
        blocked_until = 0
        action_taken = f"warn_{new_warnings}"

        if new_warnings >= self.max_warnings_before_block:
            blocked_until = now + self.block_duration_seconds
            action_taken = f"block_{self.block_duration_seconds}s"

        await conn.execute(
            """
            INSERT INTO user_penalties (user_id, warnings_count, last_warning_at, blocked_until)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(user_id) DO UPDATE SET
                warnings_count = excluded.warnings_count,
                last_warning_at = excluded.last_warning_at,
                blocked_until = excluded.blocked_until
            """,
            (user_id, new_warnings, now, blocked_until),
        )
        await conn.execute(
            """
            INSERT INTO security_events (user_id, session_key, category, reason, raw_snippet, action_taken, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            """,
            (user_id, session_key, category, reason, raw_snippet[:300], action_taken, now),
        )
        await conn.commit()

        remaining = max(0, blocked_until - now)
        return PenaltyStatus(
            user_id=user_id,
            warnings_count=new_warnings,
            blocked_until=blocked_until,
            is_blocked=remaining > 0,
            remaining_block_seconds=remaining,
        )
