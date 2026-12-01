"""Exercise the gated browse endpoint using only temporary file fixtures."""
import json
from pathlib import Path
import re
import time
from urllib.parse import urlencode
from xml.etree import ElementTree


def check(profile, port, request, launch, authorization):
    state = (profile / "state.json").read_bytes()
    directory = profile / "游戏 + Programs"
    directory.mkdir()
    (directory / "a Folder").mkdir()
    (directory / "Z folder").mkdir()
    for name in ("bravo.PS1", "Demo.txt", "zeta.ExE"):
        (directory / name).write_bytes(b"synthesized fixture bytes")
    headers = {"Authorization": authorization}
    route = "/api/browse?" + urlencode({"path": directory, "type": "executable"})

    def get(target):
        code, body, response_headers = request(None, port + 1, target, headers, include_headers=True)
        assert response_headers["Content-Type"] == "application/json"
        assert response_headers["X-Frame-Options"] == "DENY"
        assert response_headers["Content-Security-Policy"] == "frame-ancestors 'none';"
        assert b"synthesized fixture bytes" not in body
        return code, json.loads(body)

    server = launch()
    try:
        for _ in range(60):
            if server.poll() is not None:
                raise RuntimeError("test Host exited before management was ready")
            try:
                code, listing = get(route)
                break
            except ConnectionRefusedError:
                time.sleep(.1)
        else:
            raise RuntimeError("browse management did not become ready")
        assert code == 200
        assert Path(listing["path"]).samefile(directory) and Path(listing["parent"]).samefile(profile)
        assert [(item["name"], item["type"]) for item in listing["entries"]] == [
            ("a Folder", "directory"), ("Z folder", "directory"), ("bravo.PS1", "file"), ("zeta.ExE", "file")
        ]
        assert all(Path(item["path"]).samefile(directory / item["name"]) for item in listing["entries"])
        code, listing = get("/api/browse")
        assert code == 200 and listing["path"] == listing["parent"] == ""
        assert listing["entries"] and all(re.fullmatch(r"[A-Z]:\\", item["name"]) and
            item["type"] == "directory" and item["path"] == item["name"] for item in listing["entries"])
        missing = "/api/browse?" + urlencode({"path": directory / "absent/missing"})
        assert get(missing) == (400, {"status_code": 400, "status": False, "error": "Path is not a directory"})
        assert get("/api/browse?path=example%00text")[0] == 400
        for credential in ("", "Basic invalid"):
            status, response = request(None, port + 1, route, {"Authorization": credential})
            assert status == 401 and json.loads(response) == {"status": False}
        code, xml = request("client", port - 5, route, headers)
        assert code == 200 and ElementTree.fromstring(xml).get("status_code") == "404"
    finally:
        if server.poll() is None:
            server.terminate()
        server.wait(10)
    assert (profile / "state.json").read_bytes() == state
    print("Authenticated browse, UTF-8 paths, filters, framing headers, errors, drives and stream isolation passed.")
