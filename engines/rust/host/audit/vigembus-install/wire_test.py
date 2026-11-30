"""Exercise the installation route without starting a driver installer."""

import json
import shutil
import time


def check(profile, port, request, launch, header, host):
    engine = profile / "engine"
    engine.mkdir()
    binary = engine / host.name
    shutil.copyfile(host, binary)
    (engine / "piulink-device-access.required").touch()
    pkg = engine / "scripts" / "vigembus_installer.exe"
    proc = launch(executable=binary)
    try:
        auth = {"Authorization": header}
        for _ in range(60):
            if proc.poll() is not None:
                raise RuntimeError("install test Host exited before becoming ready")
            try:
                status, data = request(None, port + 1, "/api/csrf-token", auth)
                break
            except ConnectionRefusedError:
                time.sleep(0.1)
        else:
            raise RuntimeError("install test Host did not become ready")
        assert status == 200
        valid = {**auth, "X-CSRF-Token": json.loads(data)["csrf_token"]}
        route = "/api/vigembus/install"

        def post(headers, body=None):
            status, data = request(None, port + 1, route, headers, body, method="POST")
            return status, json.loads(data)

        assert request(None, port + 1, route, valid)[0] == 404
        assert post({"X-CSRF-Token": valid["X-CSRF-Token"]}, b"{}")[0] == 401
        assert post(auth, b"{}") == (
            400, {"status": False, "status_code": 400, "error": "Missing CSRF token"}
        )
        assert post({**valid, "X-CSRF-Token": "invalid"})[0] == 400
        assert post({**valid, "Origin": "https://unrelated.invalid"})[0] == 403
        missing = (200, {"status": False, "error": "ViGEmBus installer not found"})
        assert post(valid) == missing
        assert post(valid, b'{"installer":"ignored.exe"}') == missing

        pkg.parent.mkdir()
        pkg.write_bytes(b"fixture")
        for length, error in ((7, "unexpected file size"), (6_288_904, "unexpected SHA-256")):
            with pkg.open("r+b") as stream:
                stream.truncate(length)
            assert post(valid) == (
                200, {"status": False, "error": f"ViGEmBus installer failed verification: {error}"}
            )
        pkg.unlink()
        assert post(valid) == missing
        assert request(None, port + 1, "/api/vigembus/status", auth)[0] == 200
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=10)
    print("ViGEmBus HTTPS admission, missing/invalid payload and recovery passed.")
