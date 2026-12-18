from __future__ import annotations

import json
import time
from dataclasses import dataclass
from typing import Any, Optional

from .db import Database


@dataclass
class SessionRecord:
    session_key: str
    channel: str
    user_id: str
    agy_conversation_id: Optional[str]
    status: str
    turn_count: int
    context_summary: str
    last_diagnostic_payload: Optional[str]
    last_diag_hash: Optional[str]
    created_at: int
    updated_at: int


@dataclass(frozen=True)
class SessionReceipt:
    receipt: str
    platform: str
    device_role: str
    summary: str
    created_at: int


@dataclass(frozen=True)
class MessageRecord:
    session_key: str
    role: str
    content: str
    qq_msg_id: Optional[str] = None


@dataclass(frozen=True)
class PassiveGroupMessage:
    group_id: str
    user_id: str
    content: str
    attachments: list[dict[str, Any]]
    created_at: int
    qq_msg_id: Optional[str] = None


class SessionManager:
    """Manages per-user/per-group session state, TTL rollover, receipts, and message history."""

    def __init__(
        self,
        db: Database,
        *,
        session_ttl_seconds: int = 21600,
        max_turns_per_session: int = 20,
    ) -> None:
        self.db = db
        self.session_ttl_seconds = session_ttl_seconds
        self.max_turns_per_session = max_turns_per_session

    async def get_or_create(
        self, session_key: str, *, channel: str = "group", user_id: str = ""
    ) -> tuple[SessionRecord, bool]:
        conn = await self.db.init()
        now = int(time.time())
        async with conn.execute(
            "SELECT * FROM sessions WHERE session_key = ?", (session_key,)
        ) as cursor:
            row = await cursor.fetchone()

        if row is not None:
            idle_seconds = now - int(row["updated_at"])
            turn_count = int(row["turn_count"] or 0)
            rolled_over = False
            agy_conv_id = row["agy_conversation_id"]
            status = row["status"]

            if agy_conv_id and (
                idle_seconds > self.session_ttl_seconds
                or turn_count >= self.max_turns_per_session
            ):
                agy_conv_id = None
                turn_count = 0
                status = "active"
                rolled_over = True
                await conn.execute(
                    """
                    UPDATE sessions
                    SET agy_conversation_id = NULL, turn_count = 0, status = 'active', updated_at = ?
                    WHERE session_key = ?
                    """,
                    (now, session_key),
                )
                await conn.commit()

            return (
                SessionRecord(
                    session_key=row["session_key"],
                    channel=row["channel"] or channel,
                    user_id=row["user_id"] or user_id,
                    agy_conversation_id=agy_conv_id,
                    status=status,
                    turn_count=turn_count,
                    context_summary=row["context_summary"] or "",
                    last_diagnostic_payload=row["last_diagnostic_payload"],
                    last_diag_hash=row["last_diag_hash"],
                    created_at=row["created_at"],
                    updated_at=row["updated_at"],
                ),
                rolled_over,
            )

        await conn.execute(
            """
            INSERT INTO sessions (
                session_key, channel, user_id, agy_conversation_id, status,
                turn_count, context_summary, last_diagnostic_payload, last_diag_hash,
                created_at, updated_at
            )
            VALUES (?, ?, ?, NULL, 'active', 0, '', NULL, NULL, ?, ?)
            """,
            (session_key, channel, user_id, now, now),
        )
        await conn.commit()
        return (
            SessionRecord(
                session_key=session_key,
                channel=channel,
                user_id=user_id,
                agy_conversation_id=None,
                status="active",
                turn_count=0,
                context_summary="",
                last_diagnostic_payload=None,
                last_diag_hash=None,
                created_at=now,
                updated_at=now,
            ),
            False,
        )

    async def update(
        self,
        session_key: str,
        *,
        agy_conversation_id: Optional[str] = None,
        clear_agy_conversation: bool = False,
        status: Optional[str] = None,
        increment_turn: bool = False,
        context_summary: Optional[str] = None,
        last_diagnostic_payload: Optional[str] = None,
        last_diag_hash: Optional[str] = None,
    ) -> None:
        conn = await self.db.init()
        now = int(time.time())
        fields = ["updated_at = ?"]
        values: list[object] = [now]
        if clear_agy_conversation:
            fields.append("agy_conversation_id = NULL")
        elif agy_conversation_id is not None:
            fields.append("agy_conversation_id = ?")
            values.append(agy_conversation_id)
        if status is not None:
            fields.append("status = ?")
            values.append(status)
        if increment_turn:
            fields.append("turn_count = turn_count + 1")
        if context_summary is not None:
            fields.append("context_summary = ?")
            values.append(context_summary[:1000])
        if last_diagnostic_payload is not None:
            fields.append("last_diagnostic_payload = ?")
            values.append(last_diagnostic_payload)
        if last_diag_hash is not None:
            fields.append("last_diag_hash = ?")
            values.append(last_diag_hash)
        values.append(session_key)
        await conn.execute(
            f"UPDATE sessions SET {', '.join(fields)} WHERE session_key = ?",
            tuple(values),
        )
        await conn.commit()

    async def reset(self, session_key: str) -> None:
        conn = await self.db.init()
        now = int(time.time())
        await conn.execute(
            """
            UPDATE sessions
            SET agy_conversation_id = NULL, status = 'active', turn_count = 0,
                context_summary = '', last_diagnostic_payload = NULL, last_diag_hash = NULL, updated_at = ?
            WHERE session_key = ?
            """,
            (now, session_key),
        )
        await conn.execute(
            "DELETE FROM session_receipts WHERE session_key = ?",
            (session_key,),
        )
        await conn.commit()

    async def record_receipt(
        self,
        session_key: str,
        receipt: str,
        *,
        platform: str = "",
        device_role: str = "",
        summary: str = "",
    ) -> None:
        if not receipt:
            return
        conn = await self.db.init()
        now = int(time.time())
        await conn.execute(
            """
            INSERT INTO session_receipts (session_key, receipt, platform, device_role, summary, created_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(session_key, receipt) DO UPDATE SET
                platform = CASE WHEN excluded.platform != '' THEN excluded.platform ELSE session_receipts.platform END,
                device_role = CASE WHEN excluded.device_role != '' THEN excluded.device_role ELSE session_receipts.device_role END,
                summary = CASE WHEN excluded.summary != '' THEN excluded.summary ELSE session_receipts.summary END,
                created_at = excluded.created_at
            """,
            (session_key, receipt, platform[:64], device_role[:32], summary[:300], now),
        )
        await conn.commit()

    async def get_session_receipts(
        self, session_key: str, *, limit: int = 6
    ) -> list[SessionReceipt]:
        conn = await self.db.init()
        async with conn.execute(
            """
            SELECT receipt, platform, device_role, summary, created_at
            FROM session_receipts
            WHERE session_key = ?
            ORDER BY created_at DESC
            LIMIT ?
            """,
            (session_key, limit),
        ) as cursor:
            rows = await cursor.fetchall()
        return [
            SessionReceipt(
                receipt=str(r["receipt"]),
                platform=str(r["platform"] or ""),
                device_role=str(r["device_role"] or ""),
                summary=str(r["summary"] or ""),
                created_at=int(r["created_at"]),
            )
            for r in reversed(rows)
        ]

    async def append_message(
        self, session_key: str, role: str, content: str, *, qq_msg_id: Optional[str] = None
    ) -> None:
        conn = await self.db.init()
        now = int(time.time())
        await conn.execute(
            "INSERT INTO messages (session_key, qq_msg_id, role, content, created_at) VALUES (?, ?, ?, ?, ?)",
            (session_key, qq_msg_id, role, content, now),
        )
        await conn.commit()

    async def get_message_by_qq_id(self, qq_msg_id: str) -> Optional[str]:
        rec = await self.get_message_record_by_qq_id(qq_msg_id)
        return rec.content if rec else None

    async def get_message_record_by_qq_id(self, qq_msg_id: str) -> Optional[MessageRecord]:
        if not qq_msg_id:
            return None
        conn = await self.db.init()
        async with conn.execute(
            "SELECT session_key, role, content, qq_msg_id FROM messages WHERE qq_msg_id = ? ORDER BY id DESC LIMIT 1",
            (qq_msg_id,),
        ) as cursor:
            row = await cursor.fetchone()
        if not row:
            async with conn.execute(
                "SELECT group_id, user_id, content, qq_msg_id FROM passive_group_messages WHERE qq_msg_id = ? ORDER BY id DESC LIMIT 1",
                (qq_msg_id,),
            ) as pcursor:
                prow = await pcursor.fetchone()
            if not prow:
                return None
            return MessageRecord(
                session_key=f"group:{prow['group_id']}:{prow['user_id']}",
                role="passive",
                content=str(prow["content"]),
                qq_msg_id=prow["qq_msg_id"],
            )
        return MessageRecord(
            session_key=str(row["session_key"]),
            role=str(row["role"]),
            content=str(row["content"]),
            qq_msg_id=row["qq_msg_id"],
        )

    async def record_passive_message(
        self,
        *,
        group_id: str,
        user_id: str,
        content: str,
        attachments: Optional[list[dict[str, Any]]] = None,
        qq_msg_id: Optional[str] = None,
        max_keep_per_user: int = 12,
    ) -> None:
        if not group_id or not user_id or (not content and not attachments):
            return
        conn = await self.db.init()
        now = int(time.time())
        att_json = json.dumps(attachments or [], ensure_ascii=False)
        await conn.execute(
            """
            INSERT INTO passive_group_messages (group_id, user_id, qq_msg_id, content, attachments_json, created_at)
            VALUES (?, ?, ?, ?, ?, ?)
            """,
            (group_id, user_id, qq_msg_id, content[:500], att_json, now),
        )
        # Keep buffer compact per (group_id, user_id)
        await conn.execute(
            """
            DELETE FROM passive_group_messages
            WHERE group_id = ? AND user_id = ? AND id NOT IN (
                SELECT id FROM passive_group_messages
                WHERE group_id = ? AND user_id = ?
                ORDER BY id DESC LIMIT ?
            )
            """,
            (group_id, user_id, group_id, user_id, max_keep_per_user),
        )
        await conn.commit()

    async def get_recent_passive_messages(
        self,
        *,
        group_id: str,
        user_id: str,
        max_age_seconds: int = 1800,
        limit: int = 6,
    ) -> list[PassiveGroupMessage]:
        if not group_id or not user_id:
            return []
        conn = await self.db.init()
        cutoff = int(time.time()) - max_age_seconds
        async with conn.execute(
            """
            SELECT group_id, user_id, qq_msg_id, content, attachments_json, created_at
            FROM passive_group_messages
            WHERE group_id = ? AND user_id = ? AND created_at >= ?
            ORDER BY id DESC
            LIMIT ?
            """,
            (group_id, user_id, cutoff, limit),
        ) as cursor:
            rows = await cursor.fetchall()
        out: list[PassiveGroupMessage] = []
        for r in reversed(rows):
            try:
                atts = json.loads(r["attachments_json"] or "[]")
                if not isinstance(atts, list):
                    atts = []
            except Exception:
                atts = []
            out.append(
                PassiveGroupMessage(
                    group_id=str(r["group_id"]),
                    user_id=str(r["user_id"]),
                    content=str(r["content"] or ""),
                    attachments=atts,
                    created_at=int(r["created_at"]),
                    qq_msg_id=r["qq_msg_id"],
                )
            )
        return out

    async def prune_passive_messages(self, max_age_seconds: int = 3600) -> int:
        conn = await self.db.init()
        cutoff = int(time.time()) - max_age_seconds
        cur = await conn.execute(
            "DELETE FROM passive_group_messages WHERE created_at < ?",
            (cutoff,),
        )
        await conn.commit()
        return cur.rowcount or 0

    async def is_admin_openid(self, openid: str) -> bool:
        if not openid:
            return False
        conn = await self.db.init()
        async with conn.execute(
            "SELECT 1 FROM admin_users WHERE openid = ? LIMIT 1",
            (openid,),
        ) as cursor:
            return (await cursor.fetchone()) is not None

    async def add_admin_openid(self, openid: str, *, label: str = "1522760512") -> None:
        if not openid:
            return
        conn = await self.db.init()
        now = int(time.time())
        await conn.execute(
            """
            INSERT INTO admin_users (openid, label, created_at)
            VALUES (?, ?, ?)
            ON CONFLICT(openid) DO UPDATE SET label = excluded.label
            """,
            (openid, label[:64], now),
        )
        await conn.commit()

    async def get_recent_messages(self, session_key: str, limit: int = 6) -> list[dict[str, str]]:
        conn = await self.db.init()
        async with conn.execute(
            "SELECT role, content FROM messages WHERE session_key = ? ORDER BY id DESC LIMIT ?",
            (session_key, limit),
        ) as cursor:
            rows = await cursor.fetchall()
        return [{"role": r["role"], "content": r["content"]} for r in reversed(rows)]
