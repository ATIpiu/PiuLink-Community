from __future__ import annotations

import asyncio
import os
from typing import Optional

import aiosqlite


class Database:
    """Manages the SQLite connection, schema creation, and lightweight migrations."""

    def __init__(self, db_path: str) -> None:
        self.db_path = db_path
        self.conn: Optional[aiosqlite.Connection] = None
        self._init_lock = asyncio.Lock()

    async def init(self) -> aiosqlite.Connection:
        if self.conn is not None:
            return self.conn
        async with self._init_lock:
            if self.conn is not None:
                return self.conn
            parent = os.path.dirname(self.db_path)
            if parent:
                os.makedirs(parent, exist_ok=True)
            conn = await aiosqlite.connect(self.db_path)
            conn.row_factory = aiosqlite.Row
            await conn.executescript(
            """
            PRAGMA journal_mode=WAL;

            CREATE TABLE IF NOT EXISTS sessions (
                session_key TEXT PRIMARY KEY,
                channel TEXT NOT NULL DEFAULT 'group',
                user_id TEXT NOT NULL DEFAULT '',
                agy_conversation_id TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                turn_count INTEGER NOT NULL DEFAULT 0,
                context_summary TEXT NOT NULL DEFAULT '',
                last_diagnostic_payload TEXT,
                last_diag_hash TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_key TEXT NOT NULL,
                qq_msg_id TEXT,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session_time
                ON messages(session_key, created_at);

            CREATE TABLE IF NOT EXISTS diagnostic_cache (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_key TEXT NOT NULL,
                payload_hash TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                uploaded_receipt TEXT,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                UNIQUE(session_key, payload_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_diag_cache_expires
                ON diagnostic_cache(expires_at);

            CREATE TABLE IF NOT EXISTS session_receipts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_key TEXT NOT NULL,
                receipt TEXT NOT NULL,
                platform TEXT NOT NULL DEFAULT '',
                device_role TEXT NOT NULL DEFAULT '',
                summary TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                UNIQUE(session_key, receipt)
            );
            CREATE INDEX IF NOT EXISTS idx_session_receipts_session
                ON session_receipts(session_key, created_at);

            CREATE TABLE IF NOT EXISTS user_penalties (
                user_id TEXT PRIMARY KEY,
                warnings_count INTEGER NOT NULL DEFAULT 0,
                last_warning_at INTEGER NOT NULL DEFAULT 0,
                blocked_until INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS security_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id TEXT NOT NULL,
                session_key TEXT NOT NULL,
                category TEXT NOT NULL,
                reason TEXT NOT NULL,
                raw_snippet TEXT NOT NULL,
                action_taken TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS tickets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_key TEXT NOT NULL,
                ticket_type TEXT NOT NULL DEFAULT 'bug',
                issue_summary TEXT,
                root_cause TEXT,
                resolution TEXT,
                log_receipt_id TEXT,
                escalated INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'open',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS admin_users (
                openid TEXT PRIMARY KEY,
                label TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS passive_group_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                group_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                qq_msg_id TEXT,
                content TEXT NOT NULL,
                attachments_json TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_passive_group_user_time
                ON passive_group_messages(group_id, user_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_passive_qq_msg_id
                ON passive_group_messages(qq_msg_id);
            """
            )
            try:
                self.conn = conn
                await self._migrate_columns()
                await conn.execute(
                    "CREATE INDEX IF NOT EXISTS idx_messages_qq_msg_id ON messages(qq_msg_id)"
                )
                await conn.commit()
            except Exception:
                self.conn = None
                await conn.close()
                raise
            return conn

    async def _migrate_columns(self) -> None:
        assert self.conn is not None
        migrations = {
            "sessions": {
                "channel": "ALTER TABLE sessions ADD COLUMN channel TEXT NOT NULL DEFAULT 'group'",
                "user_id": "ALTER TABLE sessions ADD COLUMN user_id TEXT NOT NULL DEFAULT ''",
                "turn_count": "ALTER TABLE sessions ADD COLUMN turn_count INTEGER NOT NULL DEFAULT 0",
                "context_summary": "ALTER TABLE sessions ADD COLUMN context_summary TEXT NOT NULL DEFAULT ''",
                "last_diag_hash": "ALTER TABLE sessions ADD COLUMN last_diag_hash TEXT",
            },
            "messages": {
                "qq_msg_id": "ALTER TABLE messages ADD COLUMN qq_msg_id TEXT",
            },
            "tickets": {
                "ticket_type": "ALTER TABLE tickets ADD COLUMN ticket_type TEXT NOT NULL DEFAULT 'bug'",
                "status": "ALTER TABLE tickets ADD COLUMN status TEXT NOT NULL DEFAULT 'open'",
                "updated_at": "ALTER TABLE tickets ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            },
        }
        for table, cols_map in migrations.items():
            async with self.conn.execute(f"PRAGMA table_info({table})") as cursor:
                existing = {row["name"] for row in await cursor.fetchall()}
            for col, sql in cols_map.items():
                if col not in existing:
                    await self.conn.execute(sql)

    async def close(self) -> None:
        if self.conn is not None:
            await self.conn.close()
            self.conn = None
