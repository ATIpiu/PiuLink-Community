"""Verify safe display-persistence retirement on a gated Windows loopback Host."""
import hashlib
import json
import os
import shutil
import ssl
import time
from urllib.parse import urlencode
from uuid import uuid4
from xml.etree import ElementTree


def check(profile, port, request, launch, authorization):
    active = profile / "active-rust-profile"
    active.mkdir()
    for name in ("state.json", "host.pem", "host-key.pem"):
        shutil.copyfile(profile / name, active / name)
    legacy = profile / "legacy-engine" / "config" / "display_device.state"
    independent = profile / "PiuLink" / "DisplayRecovery"
    independent.mkdir(parents=True)
    legacy.parent.mkdir(parents=True)
    protected = {
        legacy: b"synthetic retired Sunshine history",
        independent / "transaction.json": b"synthetic active native recovery",
        independent / "partial-fixture.json": b"synthetic partial native recovery",
    }
    for path, content in protected.items():
        path.write_bytes(content)

    state = active / "display_device.state"
    marker = b"synthetic Rust profile persistence"
    route = "/api/reset-display-device-persistence"
    admin = port + 1
    owner = hashlib.sha256(ssl.PEM_cert_to_DER_cert((profile / "client.pem").read_text())).hexdigest()
    lease = {"mode": "1280x720x30", "requestId": str(uuid4()), "owner": owner}
    counts = []

    def send(path, data=None, *, auth=authorization, method="POST", **headers):
        if auth:
            headers["Authorization"] = auth
        body = json.dumps(data).encode() if data is not None else None
        if body is not None:
            headers["Content-Type"] = "application/json"
        return request(None, admin, path, headers, body, method, include_headers=True)

    def reset(expected=True, **kwargs):
        status, payload, headers = send(route, **kwargs)
        assert status == 200 and json.loads(payload) == {"status": expected}, (status, payload)
        assert headers["Cache-Control"] == "no-store"

    def collect_archive():
        archive = [path for path in active.glob("display_device.state.retired-*") if path not in counts]
        assert len(archive) == 1 and archive[0].read_bytes() == marker
        assert not state.exists()
        counts.extend(archive)

    def status():
        code, payload, _ = send("/api/piulink/state", method="GET")
        assert code == 200
        return json.loads(payload)

    def endpoint(path):
        return ElementTree.fromstring(request("client", port - 5, path, {})[1])

    proc = launch(active)
    try:
        for _ in range(60):
            assert proc.poll() is None
            try:
                before = status()
                break
            except ConnectionRefusedError:
                time.sleep(.1)
        else:
            raise RuntimeError("isolated Host did not become ready")

        reset()  # Absence is already clear.
        state.write_bytes(marker)
        assert send(route, auth="")[0] == 401
        assert send(route, Origin="https://unrelated.example")[0] == 403
        assert send(route, **{"X-CSRF-Token": "invalid"})[0] == 400
        assert state.read_bytes() == marker

        with state.open("rb"):
            reset(False)
            assert state.read_bytes() == marker
        reset()
        collect_archive()
        reset()
        assert len(list(active.glob("display_device.state.retired-*"))) == 1

        state.mkdir()
        reset(False)
        assert state.is_dir()
        state.rmdir()
        os.link(legacy, state)
        reset(False)
        assert state.read_bytes() == protected[legacy]
        state.unlink()

        assert send("/api/piulink/device-access", dict(
            action="arm", address="127.0.0.1", requestId=lease["requestId"], owner=owner
        ))[0] == 200
        assert send("/api/piulink/prepared", dict(lease, ready=False))[0] == 200
        state.write_bytes(marker)
        reset(data={"path": str(legacy)})
        collect_archive()
        other = dict(lease, requestId=str(uuid4()), ready=False)
        assert send("/api/piulink/prepared", other)[0] != 200
        assert send("/api/piulink/prepared", dict(lease, ready=True))[0] == 200

        state.write_bytes(marker)
        token = json.loads(send("/api/csrf-token", method="GET")[1])["csrf_token"]
        reset(Origin=f"https://localhost:{admin}", **{"X-CSRF-Token": token})
        collect_archive()

        app_id = int(endpoint("/applist").findtext("App/ID"))
        query = dict(appid=app_id, mode=lease["mode"], corever=1,
                     piulinkPrepared=lease["requestId"], rikey="01" * 16, rikeyid=1)
        launched = endpoint("/launch?" + urlencode(query))
        assert launched.findtext("gamesession") == "1", launched.attrib
        assert status()["currentApplicationId"] == app_id
        state.write_bytes(marker)
        reset(False)
        assert state.read_bytes() == marker
        assert endpoint("/cancel").findtext("cancel") == "1"
        for _ in range(80):
            if status()["currentApplicationId"] == 0:
                break
            time.sleep(.1)
        else:
            raise RuntimeError("disposable launch did not return to idle")
        reset()
        collect_archive()
        after = status()
        assert after["activeStreams"] == 0 and after["displays"] == before["displays"]
        assert all(path.read_bytes() == content for path, content in protected.items())
        assert all(path.read_bytes() == marker for path in counts)
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(10)
    print(f"Authenticated display persistence retired {len(counts)} isolated artifacts. Held and prepared "
          "leases survived, active application blocked reset, display inventory and protected state matched.")
