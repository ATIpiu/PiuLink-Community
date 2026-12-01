"""Exercise issuance and native management compatibility on gated loopback HTTPS."""

import base64
import hashlib
import json
import secrets
import string
import time
from uuid import uuid4


def check(profile, port, connection, launch, authorization):
    admin = port + 1
    state = profile / "state.json"
    config = profile / "sunshine.conf"
    original_state = state.read_bytes()
    original_config = config.read_bytes() if config.exists() else None
    browser = "https://unrelated.example"
    local = f"https://localhost:{admin}"
    token_route = "/api/csrf-token"
    config_value = {"capture": "wgc", "encoder": "software"}
    private = [
        ("/api/piulink/device-access", {"action": "revoke", "owner": "ab" * 32}),
        ("/api/piulink/prepared", {"action": "abort", "owner": "ab" * 32, "requestId": str(uuid4())}),
    ]

    def send(method, path, value=None, *, auth=authorization, token=None, **headers):
        if auth:
            headers["Authorization"] = auth
        if token is not None:
            headers["X-CSRF-Token"] = token
        if value is not None:
            headers["Content-Type"] = "application/json"
        client = connection(None, admin)
        try:
            client.request(method, path, body=None if value is None else json.dumps(value), headers=headers)
            response = client.getresponse()
            return response.status, json.loads(response.read()), response.headers
        finally:
            client.close()

    def ready(proc, auth=authorization):
        for _ in range(60):
            assert proc.poll() is None
            try:
                assert send("GET", "/api/config", auth=auth)[0] == 200
                return
            except ConnectionRefusedError:
                time.sleep(.1)
        raise RuntimeError("admin HTTPS test did not become ready")

    def obtain(auth=authorization):
        status, value, headers = send("GET", token_route, auth=auth)
        assert status == 200
        assert set(value) == {"csrf_token"}
        token = value["csrf_token"]
        assert len(token) == 32 and set(token) <= set(string.ascii_letters + string.digits + "!%&()=-")
        assert headers["Cache-Control"] == "no-store"
        assert headers["X-Frame-Options"] == "DENY"
        assert "frame-ancestors 'none'" in headers["Content-Security-Policy"]
        assert headers["Access-Control-Allow-Origin"] is None
        return token

    def bad_token(token, auth=authorization):
        status, result, _ = send("POST", "/api/config", config_value, auth=auth, token=token)
        assert status == 400 and result == {"status":False, "status_code":400, "error":"Invalid CSRF token"}

    proc = launch()
    try:
        ready(proc)
        status, result, _ = send("GET", token_route, auth="")
        assert status == 401 and "csrf_token" not in result
        status, result, _ = send("GET", token_route, Origin=browser)
        assert status == 403 and "csrf_token" not in result
        first = obtain()
        assert send("POST", "/api/config", config_value, auth="", token=first)[0] == 401
        assert send("POST", "/api/config", config_value, token=first, Origin=browser)[0] == 403
        assert send("POST", "/api/config", config_value, token=first, Referer=browser + "/")[0] == 403
        assert send("POST", "/api/config", config_value, token=first, Origin=browser, Referer=local + "/")[0] == 403
        assert send("POST", "/api/config?csrf_token=fixture")[0] == 404
        bad_token("invalid")
        assert (config.read_bytes() if config.exists() else None) == original_config
        assert send("POST", "/api/config", config_value)[0] == 200
        assert send("POST", "/api/config", config_value, token=first, Origin=local, Referer=local + "/")[0] == 200
        second = obtain()
        assert first != second
        bad_token(first)
        for route, data in private:
            assert send("POST", route, data, token=second, Origin=browser)[0] == 403
            assert send("POST", route, data, token=first)[0] == 400
            assert send("POST", route, data, token=second)[0] == 200
            assert send("POST", route, data)[0] == 200

        # A credential generation change in this disposable profile leaves the
        # gate authenticating the current account and invalidates its old token.
        current = json.loads(original_state)
        secret, salt = secrets.token_hex(12), secrets.token_hex(8)
        current["salt"] = salt
        current["password"] = hashlib.sha256((secret + salt).encode()).digest()[::-1].hex()
        changed = profile / "csrf-new-state.json"
        changed.write_text(json.dumps(current))
        changed.replace(state)
        replacement = "Basic " + base64.b64encode((current["username"] + ":" + secret).encode()).decode()
        assert send("POST", "/api/config", config_value, auth=authorization, token=second)[0] == 401
        bad_token(second, auth=replacement)
        third = obtain(auth=replacement)
        assert send("POST", "/api/config", config_value, auth=replacement, token=third)[0] == 200

        assert send("POST", "/api/restart", {}, auth=replacement)[0] == 200
        assert proc.wait(timeout=10) == 0
        proc = launch()
        ready(proc, auth=replacement)
        bad_token(third, auth=replacement)
        assert send("POST", "/api/config", config_value, auth=replacement)[0] == 200
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=10)
        state.write_bytes(original_state)
        if original_config is None:
            config.unlink(missing_ok=True)
        else:
            config.write_bytes(original_config)
    print("Authenticated CSRF issuance, origin gates, rotation, native writes and credential/restart invalidation passed.")
