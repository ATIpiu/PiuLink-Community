"""Exercise authenticated Windows Host diagnostics with synthetic privacy markers."""
import json
import re
import time
from urllib.parse import urlencode
from xml.etree import ElementTree


def check(profile, port, request, launch, authorization):
    state_file = profile / "state.json"
    identity = state_file.read_bytes()
    config = profile / "sunshine.conf"
    previous = config.read_bytes() if config.exists() else None
    legacy = profile / "synthetic-old-sunshine.log"
    legacy.write_text("fixture-legacy-history-must-not-be-returned", encoding="utf-8")
    settings = f"log_path = {legacy}\nfixture_option = fixture-private-profile-value\n"
    config.write_text(settings, encoding="utf-8")
    history = profile / "session-diagnostics.v1"
    # This temporary profile already ran the pairing fixtures.
    history.unlink(missing_ok=True)
    route = "/api/logs"
    markers = [
        b"fixture-legacy-history-must-not-be-returned",
        b"fixture-private-profile-value",
        b"fixture-private-request-value",
        authorization.encode(),
    ]

    def get(target=route, *, starts=1):
        status, body, headers = request(None, port + 1, target, {"Authorization": authorization},
                                        include_headers=True)
        assert status == 200 and headers["Content-Type"] == "text/plain"
        assert headers["X-Frame-Options"] == "DENY"
        assert headers["Content-Security-Policy"] == "frame-ancestors 'none';"
        assert headers["Cache-Control"] == "no-store"
        assert int(headers["Content-Length"]) == len(body)
        assert all(marker not in body for marker in markers)
        lines = body.decode("utf-8").splitlines()
        assert 1 <= len(lines) <= 256
        assert all(re.fullmatch(r"\[\+\d+ ms\] (INFO|WARN) [A-Za-z ]+", line) for line in lines)
        assert sum(line.endswith("INFO Host listeners ready") for line in lines) == starts
        return body

    def ready(server, starts):
        for _ in range(60):
            if server.poll() is not None:
                raise RuntimeError("test Host exited before management was ready")
            try:
                get(starts=starts)
                break
            except ConnectionRefusedError:
                time.sleep(.1)
        else:
            raise RuntimeError("logs management did not become ready")
        for _ in range(40):
            body = get(starts=starts)
            probes = [line for line in body.splitlines() if line.endswith(
                (b"Video encoder available", b"Video encoder unavailable")
            )]
            if len(probes) == starts:
                return body
            time.sleep(.1)
        else:
            raise RuntimeError("encoder diagnostics did not become available")

    def stop(server):
        code, response = request(None, port + 1, "/api/restart", {"Authorization": authorization},
                                 method="POST")
        assert code == 200 and json.loads(response) == {"status": True}
        assert server.wait(10) == 0

    server = launch()
    try:
        body = ready(server, 1)
        query = urlencode({"path": legacy, "probe": "fixture-private-request-value"})
        assert get(f"{route}?{query}") == body
        for credential in ("", "Basic fixture-private-request-value"):
            code, response = request(None, port + 1, route, {"Authorization": credential})
            assert code == 401 and json.loads(response) == {"status": False}
        code, xml = request("client", port - 5, route, {"Authorization": authorization})
        assert code == 200 and ElementTree.fromstring(xml).get("status_code") == "404"
        assert get() == body
        stop(server)
        persisted = history.read_bytes()
        assert persisted.startswith(b"PLDIAG01") and len(persisted) == 8 + 17 * len(body.splitlines())
        assert all(marker not in persisted for marker in markers)

        server = launch()
        after_restart = ready(server, 2)
        assert after_restart.startswith(body)
        code, _ = request(None, port + 1, route, {})
        assert code == 401
        stop(server)
        assert history.read_bytes().startswith(persisted)
    finally:
        if server.poll() is None:
            server.terminate()
        server.wait(10)
        assert config.read_text(encoding="utf-8") == settings
        if previous is None:
            config.unlink(missing_ok=True)
        else:
            config.write_bytes(previous)
    assert state_file.read_bytes() == identity
    print(f"Authenticated diagnostics, privacy and headers passed. Restart retained {len(body.splitlines())} records and appended {len(after_restart.splitlines()) - len(body.splitlines())}.")
