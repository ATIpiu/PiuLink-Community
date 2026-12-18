from __future__ import annotations

import asyncio
import logging
import re
from collections import defaultdict, deque
from typing import Any, Optional

import botpy
from botpy.message import C2CMessage, GroupMessage
from botpy.types.message import Reference

from piulink_support.core.pipeline import SendFn, SupportPipeline

logger = logging.getLogger("piulink.qq_bot")


def split_chunks(text: str, limit: int = 1350) -> list[str]:
    text = text.strip()
    if len(text) <= limit:
        return [text] if text else []
    chunks: list[str] = []
    while text:
        if len(text) <= limit:
            chunks.append(text)
            break
        cut = text.rfind("\n", 0, limit)
        if cut < limit // 2:
            cut = limit
        chunks.append(text[:cut].rstrip())
        text = text[cut:].lstrip()
    return chunks


class PiuLinkBot(botpy.Client):
    """Thin QQ Official Bot SDK adapter delegating business logic to SupportPipeline."""

    def __init__(
        self,
        *,
        intents: botpy.Intents,
        pipeline: SupportPipeline,
        chunk_size: int = 1350,
        **kwargs: Any,
    ) -> None:
        super().__init__(intents=intents, **kwargs)
        self.pipeline = pipeline
        self.chunk_size = chunk_size
        self._session_locks: dict[str, asyncio.Lock] = {}
        self._prune_task: Optional[asyncio.Task[None]] = None
        self._seen_msg_ids: deque[str] = deque(maxlen=512)
        self._seen_msg_id_set: set[str] = set()
        self._register_extra_parsers()

    def _register_extra_parsers(self) -> None:
        """Register newer QQ Gateway events not yet built into qq-botpy."""
        from botpy.connection import ConnectionState

        if not hasattr(ConnectionState, "parse_group_message_create"):
            def parse_group_message_create(state_self: Any, payload: dict[str, Any]) -> None:
                data = payload.get("d") or {}
                msg = GroupMessage(state_self.api, payload.get("id", None), data)
                state_self._dispatch("group_message_create", msg, data)

            setattr(ConnectionState, "parse_group_message_create", parse_group_message_create)

        if not hasattr(ConnectionState, "parse_group_bot_recv_scope_change"):
            def parse_group_bot_recv_scope_change(state_self: Any, payload: dict[str, Any]) -> None:
                logger.info("Group bot recv scope changed: %s", payload.get("d"))

            setattr(
                ConnectionState,
                "parse_group_bot_recv_scope_change",
                parse_group_bot_recv_scope_change,
            )

        logger.info("Registered extra botpy gateway parsers on ConnectionState: group_message_create, group_bot_recv_scope_change")

    def _get_session_lock(self, session_key: str) -> asyncio.Lock:
        lock = self._session_locks.get(session_key)
        if lock is None:
            if len(self._session_locks) >= 256:
                stale = [k for k, v in self._session_locks.items() if not v.locked()]
                for k in stale[: len(stale) // 2 + 1]:
                    self._session_locks.pop(k, None)
            lock = asyncio.Lock()
            self._session_locks[session_key] = lock
        return lock

    def _mark_msg_seen(self, msg_id: Optional[str]) -> bool:
        """Returns True if msg_id was already seen (deduplicates dual gateway events)."""
        if not msg_id:
            return False
        if msg_id in self._seen_msg_id_set:
            return True
        if len(self._seen_msg_ids) == self._seen_msg_ids.maxlen:
            oldest = self._seen_msg_ids.popleft()
            self._seen_msg_id_set.discard(oldest)
        self._seen_msg_ids.append(msg_id)
        self._seen_msg_id_set.add(msg_id)
        return False

    def _is_bot_mentioned(self, message: GroupMessage, raw_data: dict[str, Any]) -> bool:
        bot_id = str(getattr(getattr(self, "robot", None), "id", "") or "").strip()
        bot_name = str(getattr(getattr(self, "robot", None), "name", "") or "").strip()
        content = (getattr(message, "content", None) or "").strip()

        # 1. Explicit mentions array in raw payload
        mentions = raw_data.get("mentions") or []
        if isinstance(mentions, list):
            for m in mentions:
                if not isinstance(m, dict):
                    continue
                if m.get("bot") is True:
                    return True
                mid = str(m.get("id") or m.get("user_openid") or m.get("member_openid") or "")
                mname = str(m.get("username") or "")
                if bot_id and mid == bot_id:
                    return True
                if bot_name and mname == bot_name:
                    return True

        # 2. Content <@!bot_id> / <@bot_id> / @bot_name
        if bot_id and (f"<@!{bot_id}>" in content or f"<@{bot_id}>" in content):
            return True
        if bot_name and f"@{bot_name}" in content:
            return True
        return False

    async def on_ready(self) -> None:
        await self.pipeline.db.init()
        if self._prune_task is None or self._prune_task.done():
            self._prune_task = asyncio.create_task(self._periodic_prune())
        logger.info("QQ Bot [%s] is ready and listening.", getattr(self.robot, "name", "PiuLink"))

    async def _periodic_prune(self) -> None:
        while True:
            try:
                await asyncio.sleep(1800)
                deleted = await self.pipeline.cache.prune_expired()
                pruned_passive = await self.pipeline.sessions.prune_passive_messages()
                if deleted or pruned_passive:
                    logger.info(
                        "Pruned %d expired cache entries and %d passive messages.",
                        deleted,
                        pruned_passive,
                    )
            except asyncio.CancelledError:
                break
            except Exception as exc:
                logger.warning("Cache prune error: %s", exc)

    async def on_group_add_robot(self, event: Any) -> None:
        group_openid = getattr(event, "group_openid", None) or (
            event.get("group_openid") if isinstance(event, dict) else None
        )
        logger.info("Bot added to group: %s", group_openid)

    async def on_group_del_robot(self, event: Any) -> None:
        group_openid = getattr(event, "group_openid", None) or (
            event.get("group_openid") if isinstance(event, dict) else None
        )
        logger.info("Bot removed from group: %s", group_openid)

    async def on_group_message_create(
        self, message: GroupMessage, raw_data: Optional[dict[str, Any]] = None
    ) -> None:
        """Handle GROUP_MESSAGE_CREATE (when full group message scope is enabled):
        - If the bot is @mentioned OR bound admin quotes a bot message -> process as active reply.
        - Otherwise -> passively buffer as user context without replying.
        """
        raw = raw_data if isinstance(raw_data, dict) else {}
        group_id = getattr(message, "group_openid", None)
        author = getattr(message, "author", None)
        user_id = getattr(author, "member_openid", None) if author else None
        if not group_id or not user_id:
            return

        ref_msg_id = getattr(getattr(message, "message_reference", None), "message_id", None)
        if not ref_msg_id and isinstance(raw.get("message_reference"), dict):
            ref_msg_id = raw["message_reference"].get("message_id")

        is_mentioned = self._is_bot_mentioned(message, raw)
        is_admin_quote = False
        if not is_mentioned and ref_msg_id and await self.pipeline.is_admin(user_id):
            rec = await self.pipeline.sessions.get_message_record_by_qq_id(ref_msg_id)
            if rec is not None and rec.role == "assistant":
                is_admin_quote = True

        def _extract_non_bot_mentions(message: GroupMessage, raw_data: dict[str, Any]) -> list[str]:
            bot_id = str(getattr(getattr(self, "robot", None), "id", "") or "").strip()
            out: list[str] = []
            for m in (raw_data.get("mentions") or []):
                if not isinstance(m, dict) or m.get("bot") is True:
                    continue
                mid = str(m.get("id") or m.get("member_openid") or m.get("user_openid") or "").strip()
                if mid and mid != bot_id and mid not in out:
                    out.append(mid)
            for m in re.finditer(r"<@!?([A-Za-z0-9_]+)>", getattr(message, "content", None) or ""):
                mid = m.group(1).strip()
                if mid and mid != bot_id and mid not in out:
                    out.append(mid)
            return out

        if is_mentioned or is_admin_quote:
            await self.on_group_at_message_create(
                message,
                mentioned_user_ids=_extract_non_bot_mentions(message, raw),
            )
            return

        content = (getattr(message, "content", None) or "").strip()
        atts = getattr(message, "attachments", None) or []
        try:
            await self.pipeline.record_passive_group_message(
                group_id=group_id,
                user_id=user_id,
                content=content,
                attachments=atts,
                qq_msg_id=getattr(message, "id", None),
            )
        except Exception as exc:
            logger.debug("Failed to buffer passive group message: %s", exc)

    async def on_group_at_message_create(
        self,
        message: GroupMessage,
        *,
        mentioned_user_ids: Optional[list[str]] = None,
    ) -> None:
        if self._mark_msg_seen(getattr(message, "id", None)):
            return
        group_id = message.group_openid
        user_id = message.author.member_openid
        default_session_key = f"group:{group_id}:{user_id}"
        bot_name = str(getattr(getattr(self, "robot", None), "name", "") or "").strip()
        content = re.sub(r"^(?:<@!?\w+>\s*)+", "", (message.content or "")).strip()
        if bot_name and content.startswith(f"@{bot_name}"):
            content = content[len(bot_name) + 1 :].strip()
        ref_msg_id = getattr(getattr(message, "message_reference", None), "message_id", None)
        if mentioned_user_ids is None:
            bot_id = str(getattr(getattr(self, "robot", None), "id", "") or "").strip()
            mentioned_user_ids = [
                m.group(1)
                for m in re.finditer(r"<@!?([A-Za-z0-9_]+)>", message.content or "")
                if m.group(1) != bot_id
            ]
        effective_session_key = await self.pipeline.resolve_effective_session_key(
            default_session_key=default_session_key,
            group_id=group_id,
            user_id=user_id,
            ref_msg_id=ref_msg_id,
            mentioned_user_ids=mentioned_user_ids,
        )

        async def send_text(text: str, seq: int) -> Optional[str]:
            ref = (
                Reference(message_id=message.id, ignore_get_message_error=True)
                if message.id
                else None
            )
            try:
                resp = await self.api.post_group_message(
                    group_openid=group_id,
                    msg_type=0,
                    content=text,
                    message_reference=ref,
                    msg_id=message.id,
                    msg_seq=seq,
                )
            except Exception as exc:
                if ref is not None:
                    logger.warning("Group reply with message_reference failed (%s), retrying.", exc)
                    resp = await self.api.post_group_message(
                        group_openid=group_id,
                        msg_type=0,
                        content=text,
                        msg_id=message.id,
                        msg_seq=seq,
                    )
                else:
                    raise
            return getattr(resp, "id", None) or (resp.get("id") if isinstance(resp, dict) else None)

        atts = getattr(message, "attachments", None) or []
        logger.info(
            "Group @ msg_id=%s user=%s session=%s ref=%s atts=%d content=%r",
            message.id,
            user_id,
            effective_session_key,
            ref_msg_id,
            len(atts),
            content[:80],
        )
        async with self._session_locks[effective_session_key]:
            await self.pipeline.process(
                session_key=default_session_key,
                channel="group",
                user_id=user_id,
                content=content,
                attachments=atts,
                incoming_msg_id=message.id,
                ref_msg_id=ref_msg_id,
                mentioned_user_ids=mentioned_user_ids,
                send_text=send_text,
                send_chunked=self._send_chunked,
            )

    async def on_c2c_message_create(self, message: C2CMessage) -> None:
        if self._mark_msg_seen(getattr(message, "id", None)):
            logger.debug("Skipping duplicate c2c message id=%s", message.id)
            return
        user_id = message.author.user_openid
        session_key = f"c2c:{user_id}"
        content = (message.content or "").strip()

        async def send_text(text: str, seq: int) -> Optional[str]:
            resp = await self.api.post_c2c_message(
                openid=user_id,
                msg_type=0,
                content=text,
                msg_id=message.id,
                msg_seq=seq,
            )
            return getattr(resp, "id", None) or (resp.get("id") if isinstance(resp, dict) else None)

        ref_msg_id = getattr(getattr(message, "message_reference", None), "message_id", None)
        atts = getattr(message, "attachments", None) or []
        logger.info(
            "C2C msg_id=%s user=%s ref=%s atts=%d content=%r",
            message.id,
            user_id,
            ref_msg_id,
            len(atts),
            content[:80],
        )
        async with self._get_session_lock(session_key):
            await self.pipeline.process(
                session_key=session_key,
                channel="c2c",
                user_id=user_id,
                content=content,
                attachments=atts,
                incoming_msg_id=message.id,
                ref_msg_id=ref_msg_id,
                send_text=send_text,
                send_chunked=self._send_chunked,
            )

    async def _send_chunked(
        self, text: str, start_seq: int, send_fn: SendFn
    ) -> tuple[int, Optional[str]]:
        seq = start_seq
        last_msg_id: Optional[str] = None
        for chunk in split_chunks(text, self.chunk_size):
            last_msg_id = await send_fn(chunk, seq)
            seq += 1
        return seq, last_msg_id
