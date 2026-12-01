"""Exercise the installed-protocol entry points using the disposable paired-client fixture."""
from concurrent.futures import ThreadPoolExecutor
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
    def save(entry, *, header=authorization, origin=None, media_type="application/json; charset=utf-8"):
        headers = {"Authorization": header, "Content-Type": media_type}
        if origin:
            headers["Origin"] = origin
        return request(None, port + 1, "/api/apps", headers, json.dumps(entry).encode())
    def delete(index, *, origin=None):
        headers = {"Authorization": authorization}
        if origin:
            headers["Origin"] = origin
        return request(None, port + 1, f"/api/apps/{index}", headers, method="DELETE")
    try:
        assert request(None, port + 1, "/api/apps", {})[0] == 401
        assert management()[1] == json.loads(default)
        apps = listing()
        assert [r[0] for r in apps] == ["Desktop", "Steam Big Picture"]
        assert apps[0][2] == apps[1][2] and apps[0][2] in {"0", "1"}
        for (_, app_id, _), name in zip(apps, ("desktop.png", "steam.png")):
            status, data = request("client", port - 5, "/appasset?appid=" + str(app_id), {})
            assert status == 200 and data == (assets / name).read_bytes()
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
        entry = {"name":"QA application", "index":-1, "prep-cmd":[], "detached":None, "custom":["retained"]}
        assert save(entry, header="")[0] == 401
        assert save(entry, origin="https://other.example")[0] == 403
        assert save(entry, media_type="text/plain")[0] == 400
        assert delete(0, origin="https://other.example")[0] == 403
        assert path.read_bytes() == default
        status, body = save(entry)
        assert status == 200 and json.loads(body) == {"status": True}
        saved = management()[1]
        assert saved["apps"][1] == {"name":"QA application", "custom":["retained"]}
        assert [row[0] for row in listing()] == ["Desktop", "QA application", "Steam Big Picture"]
        status, body = save({"name":"A", "index":1})
        assert status == 200 and json.loads(body)["status"] is True
        assert [row[0] for row in listing()] == ["A", "Desktop", "Steam Big Picture"]
        updated = path.read_bytes()
        assert save({"name":"Bad command", "index":0, "cmd":False})[0] == 400
        assert save({"name":"Stale index", "index":99})[0] == 400
        assert delete(99)[0] == 400
        assert path.read_bytes() == updated
        status, body = delete(0)
        assert status == 200 and json.loads(body) == {"status":True, "result":"application 0 deleted"}
        assert listing() == apps
        path.write_text('{"env":{"Z":"First","A":"$(Z) Second"},"custom":{"tuple":[2,1]},"apps":[]}')
        with ThreadPoolExecutor(max_workers=4) as pool:
            replies = list(pool.map(save, [{"index":-1, "name":"$(A) "+str(i)} for i in range(4)]))
        assert all(code == 200 and json.loads(body)["status"] for code, body in replies)
        assert [row[0] for row in listing()] == ["First Second "+str(i) for i in range(4)]
        assert management()[1]["custom"] == {"tuple":[2,1]}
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
        print("Catalog, covers, authenticated edits, concurrent additions, rollback and legacy Desktop launch passed.")
    finally:
        path.write_bytes(default)
