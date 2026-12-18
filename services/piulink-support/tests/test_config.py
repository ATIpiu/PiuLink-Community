from __future__ import annotations

import os
import unittest
from pathlib import Path

from piulink_support.config import load_config

BASE_DIR = Path(__file__).resolve().parent.parent


class TestConfig(unittest.TestCase):
    def test_load_default_config(self) -> None:
        cfg = load_config(BASE_DIR / "config.yaml", base_dir=BASE_DIR)
        self.assertEqual(cfg.bot.app_id_env, "QQ_APP_ID")
        self.assertEqual(cfg.bot.secret_env, "QQ_APP_SECRET")
        self.assertEqual(cfg.agy.model, "gemini-4-hydrogen")
        self.assertEqual(cfg.log_server.max_payload_bytes, 16384)
        self.assertEqual(cfg.log_server.read_token_env, "PIULINK_DIAGNOSTICS_READ_TOKEN")
        self.assertTrue(cfg.log_server.endpoint.endswith("/piulink/v1/diagnostics"))

    def test_resolve_read_token_from_env(self) -> None:
        cfg = load_config(BASE_DIR / "config.yaml", base_dir=BASE_DIR)
        old = os.environ.get("PIULINK_DIAGNOSTICS_READ_TOKEN")
        try:
            os.environ["PIULINK_DIAGNOSTICS_READ_TOKEN"] = "  secret-token-123  "
            self.assertEqual(cfg.log_server.resolve_read_token(), "secret-token-123")
        finally:
            if old is None:
                os.environ.pop("PIULINK_DIAGNOSTICS_READ_TOKEN", None)
            else:
                os.environ["PIULINK_DIAGNOSTICS_READ_TOKEN"] = old


if __name__ == "__main__":
    unittest.main()
