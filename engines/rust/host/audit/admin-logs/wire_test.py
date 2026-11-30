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
    route = "/api/logs"
    markers = [
        b"fixture-legacy-history-must-not-be-returned",
        b"fixture-private-profile-value",
        b"fixture-private-request-value",
        authorization.encode(),
    ]

    def get(target=route):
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
        assert sum(line.endswith("INFO Host listeners ready") for line in lines) == 1
        return body

    server = launch()
    try:
        for _ in range(60):
            if server.poll() is not None:
                raise RuntimeError("test Host exited before management was ready")
            try:
                get()
                break
            except ConnectionRefusedError:
                time.sleep(.1)
        else:
            raise RuntimeError("logs management did not become ready")
        for _ in range(40):
            body = get()
            if b"Video encoder available" in body or b"Video encoder unavailable" in body:
                break
            time.sleep(.1)
        else:
            raise RuntimeError("encoder diagnostics did not become available")
        query = urlencode({"path": legacy, "probe": "fixture-private-request-value"})
        assert get(f"{route}?{query}") == body
        for credential in ("", "Basic fixture-private-request-value"):
            code, response = request(None, port + 1, route, {"Authorization": credential})
            assert code == 401 and json.loads(response) == {"status": False}
        code, xml = request("client", port - 5, route, {"Authorization": authorization})
        assert code == 200 and ElementTree.fromstring(xml).get("status_code") == "404"
        assert get() == body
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
    print("Authenticated current-worker logs, headers, profile and request isolation passed.")
