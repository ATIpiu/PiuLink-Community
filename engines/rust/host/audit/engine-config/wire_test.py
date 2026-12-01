"""Check configuration persistence and restart on the compiled gated Host."""
import json
import time


def check(profile, port, request, launch, authorization):
    config = profile / "sunshine.conf"
    original = config.read_bytes() if config.exists() else None
    identity = (profile / "state.json").read_bytes()
    admin = port + 1

    def send(method, route, value=None, *, credential=authorization, origin=None):
        headers = {"Authorization":credential, "Content-Type":"application/json"}
        if origin:
            headers["Origin"] = origin
        data = None if value is None else json.dumps(value).encode()
        status, payload = request(None, admin, route, headers, data, method)
        return status, json.loads(payload)

    def ready(server):
        for _ in range(60):
            assert server.poll() is None
            try:
                code, payload = send("GET", "/api/config")
                assert code == 200
                return payload
            except ConnectionRefusedError:
                time.sleep(.1)
        raise RuntimeError("configuration test Host did not start")

    def stop(server):
        if server.poll() is None:
            server.terminate()
        server.wait(10)

    server = launch()
    try:
        ready(server)
        saved = {
            "capture":"wgc", "encoder":"software", "stream_audio":False, "custom_option":"保留",
            "dd_mode_remapping":'{\n  "mixed": [{"note": "# is JSON text"}]\n}',
        }
        for bad in ({"global_prep_cmd":[{"do":False}]}, {"capture":"unknown"}, {"encoder":"software\nport = 80"}):
            code, payload = send("POST", "/api/config", {**saved, **bad})
            assert code == 400 and payload["status"] is False
            assert (config.read_bytes() if config.exists() else None) == original
        assert send("POST", "/api/config", saved, credential="")[0] == 401
        assert send("POST", "/api/restart", {}, origin="https://unrelated.example")[0] == 403
        assert server.poll() is None
        assert send("POST", "/api/config", saved) == (200, {"status":True})
        _, before = send("GET", "/api/config")
        assert before["dd_mode_remapping"] == saved["dd_mode_remapping"]
        assert before["custom_option"] == "保留"
        assert send("POST", "/api/restart", {}) == (200, {"status":True})
        assert server.wait(10) == 0
        server = launch()
        assert ready(server) == before
        assert (profile / "state.json").read_bytes() == identity
        status, body = request("client", port - 5, "/applist", {})
        assert status == 200 and b"<AppTitle>Desktop</AppTitle>" in body
    finally:
        stop(server)
        if original is None:
            config.unlink(missing_ok=True)
        else:
            config.write_bytes(original)
    print("Configuration readback, protected writes, rollback, restart and retained pairing passed.")
