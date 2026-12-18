from __future__ import annotations

import asyncio
import logging
import sys
from pathlib import Path

import botpy

from piulink_support.bot.media_processor import MediaProcessor
from piulink_support.bot.qq_bot import PiuLinkBot
from piulink_support.config import AppConfig, load_config
from piulink_support.core.agy_client import AgyClient
from piulink_support.core.fast_responder import FastResponder
from piulink_support.core.pipeline import SupportPipeline
from piulink_support.core.security_guard import SecurityGuard
from piulink_support.diagnostics.code_retriever import CodeKnowledgeRetriever
from piulink_support.diagnostics.log_reader import LogReader
from piulink_support.diagnostics.log_uploader import LogUploader
from piulink_support.diagnostics.manager import DiagnosticManager
from piulink_support.storage.cache import DiagnosticCacheStore
from piulink_support.storage.db import Database
from piulink_support.storage.penalties import PenaltyStore
from piulink_support.storage.sessions import SessionManager
from piulink_support.storage.tickets import TicketStore

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
)
logger = logging.getLogger("piulink.main")


def build_pipeline(cfg: AppConfig) -> SupportPipeline:
    db = Database(cfg.database.path)
    sessions = SessionManager(
        db,
        session_ttl_seconds=cfg.session.ttl_seconds,
        max_turns_per_session=cfg.session.max_turns,
    )
    cache = DiagnosticCacheStore(db, ttl_seconds=cfg.session.diag_cache_ttl_seconds)
    penalties = PenaltyStore(
        db,
        warning_decay_seconds=cfg.security.warning_decay_seconds,
        block_duration_seconds=cfg.security.block_duration_seconds,
        max_warnings_before_block=cfg.security.max_warnings_before_block,
    )
    tickets = TicketStore(db)
    diagnostics = DiagnosticManager(cfg.agy.diagnostics_path)
    guard = SecurityGuard(
        rate_limit_count=cfg.security.rate_limit_count,
        rate_limit_window_seconds=cfg.security.rate_limit_window_seconds,
        max_input_chars=cfg.security.max_input_chars,
    )
    agy = AgyClient(
        binary=cfg.agy.binary,
        workspace=cfg.agy.workspace,
        schema_path=cfg.agy.schema_path,
        diagnostics_path=cfg.agy.diagnostics_path,
        model=cfg.agy.model,
        effort=cfg.agy.effort,
        timeout_seconds=cfg.agy.timeout_seconds,
    )
    uploader = LogUploader(
        endpoint=cfg.log_server.endpoint,
        timeout_seconds=cfg.log_server.timeout_seconds,
        max_payload_bytes=cfg.log_server.max_payload_bytes,
        verify_tls=cfg.log_server.verify_tls,
    )
    log_reader = LogReader(
        endpoint=cfg.log_server.endpoint,
        read_token=cfg.log_server.resolve_read_token(),
        timeout_seconds=cfg.log_server.timeout_seconds,
        verify_tls=cfg.log_server.verify_tls,
    )
    code_retriever = CodeKnowledgeRetriever(
        cfg.code_index.path,
        max_results=cfg.code_index.max_results,
        max_chars=cfg.code_index.max_chars,
        min_score=cfg.code_index.min_score,
    )
    return SupportPipeline(
        db=db,
        sessions=sessions,
        cache=cache,
        penalties=penalties,
        tickets=tickets,
        agy=agy,
        diagnostics=diagnostics,
        uploader=uploader,
        log_reader=log_reader,
        code_retriever=code_retriever,
        admin_openids=cfg.security.admin_openids,
        admin_bind_code=cfg.security.resolve_admin_bind_code(),
        admin_label=cfg.security.admin_label,
        guard=guard,
        fast=FastResponder(),
        media=MediaProcessor(),
        ack_delay_seconds=cfg.reply.ack_delay_seconds,
        ack_text=cfg.reply.ack_text,
        max_concurrent_agy=cfg.agy.max_concurrent,
    )


def main() -> None:
    base_dir = Path(__file__).resolve().parent
    cfg = load_config(base_dir / "config.yaml", base_dir=base_dir)

    app_id, secret = cfg.bot.resolve_credentials()
    if not app_id or not secret:
        logger.error(
            "Missing %s or %s environment variables. "
            "Configure them in .env or systemd EnvironmentFile before starting.",
            cfg.bot.app_id_env,
            cfg.bot.secret_env,
        )
        sys.exit(2)

    pipeline = build_pipeline(cfg)

    # Python 3.14+: botpy.Client.__init__ calls asyncio.get_event_loop()
    loop = asyncio.new_event_loop()
    asyncio.set_event_loop(loop)

    intents = botpy.Intents(public_messages=cfg.bot.public_messages)
    client = PiuLinkBot(
        intents=intents,
        is_sandbox=cfg.bot.sandbox,
        pipeline=pipeline,
        chunk_size=cfg.reply.chunk_size,
    )

    logger.info("Starting PiuLink QQ Support Bot...")
    client.run(appid=app_id, secret=secret)


if __name__ == "__main__":
    main()
