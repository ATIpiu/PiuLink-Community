"""Exercise the installed-protocol entry points using the disposable paired-client fixture."""
import json
import hashlib
import secrets
import ssl
import time
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4
from xml.etree import ElementTree

def check(profile, port, request, authorization):
    path = profile / "apps.json"
    default = path.read_bytes()
    assets = Path(__file__).resolve().parents[2] / "assets"
    def management():
        status, data = request(None, port + 1, "/api/apps", {"Authorization": authorization})
        return status, json.loads(data)
    def listing():
        status, data = request("client", port - 5, "/applist", {})
        root = ElementTree.fromstring(data)
        assert status == 200 and root.attrib["status_code"] == "200"
        return [(r.findtext("AppTitle"), int(r.findtext("ID")), r.findtext("IsHdrSupported")) for r in root.findall("App")]
    try:
        assert request(None, port + 1, "/api/apps", {})[0] == 401
        assert management()[1] == json.loads(default)
        apps = listing()
        assert [r[0] for r in apps] == ["Desktop", "Steam Big Picture"]
        for (_, app_id, hdr), name in zip(apps, ("desktop.png", "steam.png")):
            status, data = request("client", port - 5, "/appasset?appid=" + str(app_id), {})
            assert status == 200 and data == (assets / name).read_bytes() and hdr == "0"
        assert request("client", port - 5, "/appasset?appid=0", {})[1] == (assets / "box.png").read_bytes()
        alternate = {"env":{"L":"屏幕"}, "apps":[{"name":"$(L) A&B", "exit-timeout":"7"}, {"name":"$(L) A&B"}]}
        path.write_text(json.dumps(alternate))
        assert management()[1]["apps"][0]["exit-timeout"] == 7
        aliases = listing()
        assert [r[0] for r in aliases] == ["屏幕 A&B"]*2 and aliases[0][1] != aliases[1][1]
        path.write_bytes(b"{")
        status, error = management()
        assert status == 400 and error["status_code"] == 400 and error["status"] is False
        assert listing() == aliases
        path.write_bytes(default)
        assert listing() == apps
        # Previously installed Rust clients can have cached the image-less Desktop ID.
        lease = str(uuid4())
        owner = hashlib.sha256(ssl.PEM_cert_to_DER_cert((profile / "client.pem").read_text())).hexdigest()
        def post(route, data):
            status, body = request(None, port + 1, route, {"Authorization": authorization}, json.dumps(data).encode())
            assert status == 200 and json.loads(body)["status"]
        post("/api/piulink/device-access", {"action":"arm", "address":"127.0.0.1", "requestId":lease, "owner":owner})
        for ready in (False, True):
            post("/api/piulink/prepared", {"ready":ready, "mode":"1280x720x30", "requestId":lease, "owner":owner})
        params = {"appid":958645192, "mode":"1280x720x30", "piulinkPrepared":lease,
                  "corever":1, "rikey":secrets.token_hex(16), "rikeyid":1}
        _, body = request("client", port - 5, "/launch?" + urlencode(params), {})
        launch = ElementTree.fromstring(body)
        assert launch.findtext("gamesession") == "1", launch.attrib
        def state():
            return json.loads(request(None, port + 1, "/api/piulink/state", {"Authorization":authorization})[1])
        try:
            assert state()["currentApplicationId"] == apps[0][1] == 881448767
        finally:
            request("client", port - 5, "/cancel", {})
        for _ in range(40):
            if state()["currentApplicationId"] == 0: break
            time.sleep(.1)
        else: raise RuntimeError("session did not release the selected app")
        print("Catalog, covers, recovery and legacy Desktop launch with canonical current ID passed.")
    finally:
        path.write_bytes(default)
