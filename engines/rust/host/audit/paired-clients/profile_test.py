"""Exercise the gated Windows executable on loopback with a disposable legacy profile."""
import argparse
import base64
import hashlib
import http.client
import json
import os
import runpy
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
from uuid import UUID, uuid4

parser = argparse.ArgumentParser()
parser.add_argument("--host", required=True, type=Path)
parser.add_argument("--openssl", required=True, type=Path)
parser.add_argument("--port", required=True, type=int)
parser.add_argument("--check-catalog", action="store_true")
parser.add_argument("--check-lifecycle", action="store_true")
parser.add_argument("--check-pairing-changes", action="store_true")
parser.add_argument("--check-configuration", action="store_true")
parser.add_argument("--check-csrf", action="store_true")
parser.add_argument("--check-password", action="store_true")
parser.add_argument("--check-readonly-management", action="store_true")
parser.add_argument("--check-browse", action="store_true")
parser.add_argument("--check-logs", action="store_true")
parser.add_argument("--check-cover-upload", action="store_true")
parser.add_argument("--check-reset-display-persistence", action="store_true")
parser.add_argument("--check-vigembus-install", action="store_true")
parser.add_argument("--expected-vigembus-version", default="")
args = parser.parse_args()
if args.check_catalog or args.check_lifecycle or args.check_reset_display_persistence:
    # A launch binds the media sockets even when the test only requests negotiation.
    for offset in (9, 10, 11):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.bind(("127.0.0.1", args.port + offset))
host = args.host.resolve()
assert host.with_name("piulink-device-access.required").is_file()
env = dict(os.environ, PIULINK_BIND_ADDRESS="127.0.0.1")
with tempfile.TemporaryDirectory(prefix="PiuLink-profile-test-") as tmp:
    profile = Path(tmp)
    if any((args.check_readonly_management, args.check_browse, args.check_logs,
            args.check_cover_upload, args.check_password, args.check_reset_display_persistence,
            args.check_vigembus_install)):
        env["LOCALAPPDATA"] = str(profile)
    (profile / "openssl.cnf").write_text("[req]\ndistinguished_name=dn\n[dn]\n")
    for name in ("host", "client", "held"):
        subprocess.run([args.openssl.resolve(), "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-config", "openssl.cnf", "-subj", "/CN=" + name, "-addext", "subjectAltName=IP:127.0.0.1",
            "-addext", "extendedKeyUsage=" + ("serverAuth" if name == "host" else "clientAuth"),
            "-keyout", name + "-key.pem", "-out", name + ".pem"], cwd=profile, check=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    peer = (profile / "client.pem").read_text()
    held = (profile / "held.pem").read_text()
    secret, salt = secrets.token_hex(12), secrets.token_hex(8)
    header = "Basic " + base64.b64encode(("qa:" + secret).encode()).decode()
    state = {"username": "qa", "salt": salt, "password": hashlib.sha256((secret+salt).encode()).digest()[::-1].hex(),
             "root": {"uniqueid": str(uuid4()), "devices": [{"uniqueid": "old", "keep": 9, "certs": [peer, held]}],
                      "named_devices": [{"name": "held", "uuid": "existing", "cert": held, "enabled": "false"}]}}
    path = profile / "state.json"
    path.write_text(json.dumps(state))
    def launch(directory=profile, *, executable=host):
        return subprocess.Popen([executable, directory, str(args.port), "PairingAudit"], env=env,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def connection(client, port):
        tls = ssl.create_default_context(cafile=str(profile / "host.pem"))
        if client:
            tls.load_cert_chain(profile / (client + ".pem"), profile / (client + "-key.pem"))
        return http.client.HTTPSConnection("127.0.0.1", port, context=tls, timeout=3)

    def request(client, port, route, headers, body=None, method=None, *, include_headers=False):
        conn = connection(client, port)
        try:
            conn.request(method or ("POST" if body is not None else "GET"), route, body=body, headers=headers)
            resp = conn.getresponse()
            data = resp.read()
            if include_headers:
                return resp.status, data, dict(resp.getheaders())
            return resp.status, data
        finally:
            conn.close()

    def verify(expected_id=None, *, lifecycle=False):
        proc = launch()
        try:
            for attempt in range(60):
                if proc.poll() is not None:
                    raise RuntimeError("test Host exited before it became ready")
                try:
                    status, data = request(None, args.port+1, "/api/clients/list", {"Authorization": header})
                    break
                except ConnectionRefusedError:
                    time.sleep(.1)
            else:
                raise RuntimeError("test Host did not become ready")
            assert status == 200
            response = json.loads(data)
            assert response["status"] is True
            first, second = response["named_certs"]
            assert set(first) == {"name", "uuid", "enabled"} and first["name"] == "" and first["enabled"] is True
            assert UUID(first["uuid"]).version == 4 and (expected_id is None or expected_id == first["uuid"])
            assert second == {"name": "held", "uuid": "existing", "enabled": False}
            persisted = json.loads(path.read_bytes())
            assert persisted["root"]["devices"] == [{"uniqueid": "old", "keep": 9, "certs": []}]
            assert persisted["root"]["named_devices"][0]["cert"] == peer
            assert persisted["root"]["named_devices"][1] == state["root"]["named_devices"][0]
            assert request(None, args.port+1, "/api/clients/list", {})[0] == 401
            status, body = request("client", args.port-5, "/serverinfo?uniqueid=qa", {})
            assert status == 200 and b"<PairStatus>1</PairStatus>" in body
            if args.check_catalog and expected_id is None:
                # A duplicate process must acquire ownership before importing or creating files.
                catalog = profile / "apps.json"
                saved_catalog = catalog.read_bytes()
                catalog.unlink()
                try:
                    duplicate = subprocess.run([host, profile, str(args.port), "DuplicateAudit"],
                        env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
                    assert duplicate.returncode and b"another Rust Host owns this profile" in duplicate.stderr
                    assert not catalog.exists() and proc.poll() is None
                finally:
                    catalog.write_bytes(saved_catalog)
                script = Path(__file__).resolve().parents[1] / "app-catalog/wire_test.py"
                runpy.run_path(str(script))["check"](profile, args.port, request, header)
            if lifecycle:
                script = Path(__file__).resolve().parents[1] / "app-lifecycle/wire_test.py"
                runpy.run_path(str(script))["check"](profile, args.port, request, header)
            try:
                status, _ = request("held", args.port-5, "/serverinfo?uniqueid=qa", {})
            except (ssl.SSLError, ConnectionResetError, ConnectionAbortedError, http.client.RemoteDisconnected):
                pass
            else:
                assert status in (401, 403)
            return first["uuid"]
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)

    imported_id = verify()
    saved = path.read_bytes()
    if args.check_lifecycle:
        settings = profile / "sunshine.conf"
        settings.write_text('global_prep_cmd=[{"do":',encoding="utf8")
        proc = launch()
        try:
            assert proc.wait(timeout=5) != 0 and path.read_bytes() == saved
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)
        settings.write_text('global_prep_cmd = ' + json.dumps([
            {"do":"$(GLOBAL_BEFORE)","undo":"$(GLOBAL_UNDO)"},
            {"do":"$(GLOBAL_SECOND)","undo":"$(GLOBAL_SECOND_UNDO)"}], indent=2),encoding="utf8")
    verify(imported_id, lifecycle=args.check_lifecycle)
    assert path.read_bytes() == saved
    broken = json.loads(saved)
    broken["root"]["devices"][0]["certs"] = [peer, "invalid"]
    path.write_text(json.dumps(broken))
    before = path.read_bytes()
    proc = launch()
    try:
        assert proc.wait(timeout=5) != 0 and path.read_bytes() == before
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)
    path.write_bytes(saved)
    verify(imported_id)
    if args.check_configuration:
        script = Path(__file__).resolve().parents[1] / "engine-config/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_csrf:
        script = Path(__file__).resolve().parents[1] / "admin-csrf/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, connection, launch, header)
    if args.check_readonly_management:
        script = Path(__file__).resolve().parents[1] / "admin-readonly/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header, args.expected_vigembus_version)
    if args.check_vigembus_install:
        script = Path(__file__).resolve().parents[1] / "vigembus-install/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header, host)
    if args.check_browse:
        script = Path(__file__).resolve().parents[1] / "admin-browse/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_reset_display_persistence:
        script = Path(__file__).resolve().parents[1] / "reset-display-persistence/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_logs:
        script = Path(__file__).resolve().parents[1] / "admin-logs/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_cover_upload:
        script = Path(__file__).resolve().parents[1] / "cover-upload/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_password:
        script = Path(__file__).resolve().parents[1] / "admin-password/wire_test.py"
        runpy.run_path(str(script))["check"](profile, args.port, request, launch, header)
    if args.check_pairing_changes:
        script = Path(__file__).with_name("wire_test.py")
        runpy.run_path(str(script))["check"](profile, args.port, request, connection, launch, header, imported_id)
    print("Legacy import, authenticated list, paired TLS, restart, failed import and recovery passed.")
