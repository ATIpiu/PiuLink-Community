from __future__ import annotations

import time

from .db import Database


class TicketStore:
    """Persists bug reports, feature requests, resolved support, and escalations."""

    def __init__(self, db: Database) -> None:
        self.db = db

    async def create(
        self,
        session_key: str,
        *,
        ticket_type: str = "bug",
        issue_summary: str = "",
        root_cause: str = "",
        resolution: str = "",
        log_receipt_id: str = "",
        escalated: bool = False,
        status: str = "open",
    ) -> int:
        conn = await self.db.init()
        now = int(time.time())
        async with conn.execute(
            """
            INSERT INTO tickets (
                session_key, ticket_type, issue_summary, root_cause,
                resolution, log_receipt_id, escalated, status, created_at, updated_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                session_key,
                ticket_type,
                issue_summary,
                root_cause,
                resolution,
                log_receipt_id,
                1 if escalated else 0,
                status,
                now,
                now,
            ),
        ) as cursor:
            ticket_id = cursor.lastrowid
        await conn.commit()
        return int(ticket_id or 0)
