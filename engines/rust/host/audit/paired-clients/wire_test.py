"""Check device changes on a disposable gated Host profile."""
from contextlib import closing
import hashlib
import http.client
import json
import ssl
import time
from uuid import uuid4


def check(profile, port, request, connection, launch, authorization, client_id):
    admin = port + 1
    path = profile / "state.json"

    def clients():
        status, body = request(None, admin, "/api/clients/list", {"Authorization": authorization})
        assert status == 200
        return json.loads(body)["named_certs"]

    def change(route, params=None, *, origin=None, credential=authorization):
        headers = {"Authorization": credential, "Content-Type": "application/json; charset=utf-8"}
        if origin:
            headers["Origin"] = origin
        body = None if params is None else json.dumps(params).encode()
        status, payload = request(None, admin, route, headers, body, method="POST")
        return status, json.loads(payload)["status"]

    def joins(client):
        try:
            code, xml = request(client, port - 5, "/serverinfo?uniqueid=qa", {})
            return code == 200 and b"<PairStatus>1</PairStatus>" in xml
        except (ssl.SSLError, ConnectionResetError, ConnectionAbortedError, http.client.RemoteDisconnected):
            return False

    def ready():
        server = launch()
        try:
            for _ in range(60):
                assert server.poll() is None
                try:
                    clients()
                    return server
                except ConnectionRefusedError:
                    time.sleep(.1)
            raise RuntimeError("pairing test Host did not start")
        except BaseException:
            stop(server)
            raise

    def stop(server):
        if server.poll() is None:
            server.terminate()
        server.wait(10)

    uuid = {"uuid": client_id}
    update = "/api/clients/update"
    remove = "/api/clients/unpair"
    clear = "/api/clients/unpair-all"
    owner = hashlib.sha256(ssl.PEM_cert_to_DER_cert((profile / "client.pem").read_text())).hexdigest()
    server = ready()
    try:
        saved = path.read_bytes()
        assert change(update, {**uuid, "enabled": False}, credential="") == (401, False)
        assert change(remove, uuid, origin="https://other.example") == (403, False)
        assert change(clear, origin="https://other.example") == (403, False)
        assert change(update, {**uuid, "enabled": "false"}) == (400, False)
        assert change(update, {"uuid": "unknown", "enabled": False}) == (200, False)
        assert path.read_bytes() == saved
        assert change(update, {"uuid": "existing", "enabled": True}) == (200, True)
        assert joins("held")
        lease = str(uuid4())
        lease_fields = {"requestId": lease, "owner": owner}
        assert change("/api/piulink/device-access", dict(lease_fields, action="arm", address="127.0.0.1")) == (200, True)
        assert change("/api/piulink/prepared", dict(lease_fields, ready=True, mode="1280x720x30")) == (200, True)
        # A TLS connection that finished its handshake before revocation must no longer authorize requests.
        with closing(connection("client", port - 5)) as preopened:
            preopened.connect()
            assert change(update, dict(uuid, enabled=False)) == (200, True)
            preopened.request("GET", "/applist")
            response = preopened.getresponse()
            assert b'status_code="403"' in response.read()
        assert not joins("client") and joins("held")
        assert [item["enabled"] for item in clients()] == [False, True]
        # Missing enabled uses Sunshine's default true, but the old permit was revoked.
        assert change(update, uuid) == (200, True)
        assert joins("client")
        _, xml = request("client", port - 5, f"/launch?piulinkPrepared={lease}&mode=1280x720x30", {})
        assert b'status_code="403"' in xml
        assert change(remove, {"uuid": "existing"}) == (200, True)
        assert change(remove, {"uuid": "existing"}) == (200, False)
        assert not joins("held") and joins("client")
    finally:
        stop(server)

    server = ready()
    try:
        assert [(item["uuid"], item["enabled"]) for item in clients()] == [(client_id, True)]
        assert joins("client") and not joins("held")
        assert change(clear) == (200, True)
        assert clients() == [] and not joins("client")
        after = json.loads(path.read_bytes())
        assert after["root"]["uniqueid"] == json.loads(saved)["root"]["uniqueid"]
        assert after["root"]["devices"] == [{"uniqueid": "old", "keep": 9, "certs": []}]
    finally:
        stop(server)
    print("Authenticated pairing changes, old TLS and launch authorization revocation, restart and clear passed.")
