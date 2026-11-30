"""Verify authenticated atomic Windows cover uploads on a disposable Host."""
import base64
from contextlib import contextmanager
import ctypes
from ctypes import wintypes
import json
from pathlib import Path
import struct
import time
from xml.etree import ElementTree
import zlib


def fixture_png(rgb, note=b""):
    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload))

    header = chunk(b"IHDR", struct.pack(">2I5B", 1, 1, 8, 2, 0, 0, 0))
    text = chunk(b"tEXt", b"Fixture\0" + note) if note else b""
    return b"\x89PNG\r\n\x1a\n" + header + text + chunk(b"IDAT", zlib.compress(b"\0" + rgb)) + chunk(b"IEND", b"")


@contextmanager
def deny_replacement(path):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    open_file = kernel.CreateFileW
    open_file.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                          wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    open_file.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    handle = open_file(str(path), 0x80000000, 1, None, 3, 0x80, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        kernel.CloseHandle(handle)


def check(profile, port, request, launch, authorization):
    path = profile / "apps.json"
    original_catalog = path.read_bytes()
    identity = (profile / "state.json").read_bytes()
    headers = {"Authorization": authorization, "Content-Type": "application/json; charset=utf-8",
               "Origin": f"https://127.0.0.1:{port + 1}"}
    route = "/api/covers/upload"
    key = "PiuLink + QA"
    red = fixture_png(b"\xff\0\0", b"x" * 16500)
    blue = fixture_png(b"\0\0\xff")

    def data(image):
        return {"key": key, "data": base64.b64encode(image).decode()}

    def post(body, extra=None):
        return request(None, port + 1, route, {**headers, **(extra or {})},
                       json.dumps(body).encode() if not isinstance(body, bytes) else body,
                       include_headers=True)

    server = launch()
    try:
        for _ in range(60):
            if server.poll() is not None:
                raise RuntimeError("test Host exited before management was ready")
            try:
                status, body = request(None, port + 1, "/api/csrf-token", headers)
                assert status == 200
                headers["X-CSRF-Token"] = json.loads(body)["csrf_token"]
                break
            except ConnectionRefusedError:
                time.sleep(.1)
        else:
            raise RuntimeError("cover upload management did not become ready")

        assert post(data(red), {"Authorization": ""})[0] == 401
        assert post(data(red), {"Origin": "https://example.invalid"})[0] == 403
        assert post(data(red), {"X-CSRF-Token": "bad-token"})[0] == 400
        assert post(data(red), {"Content-Type": "text/plain"})[0] == 400
        assert post(b"", {"Content-Length": "4194304"})[0] == 400
        assert not (profile / "covers").exists() and path.read_bytes() == original_catalog

        status, result, metadata = post(data(red))
        response = json.loads(result)
        assert status == 200 and response["status"] is True
        assert metadata["X-Frame-Options"] == "DENY"
        image = Path(response["path"])
        assert image.parent.samefile(profile / "covers")
        assert image.name == "PiuLink%20%2B%20QA.png" and image.read_bytes() == red
        assert len(red) > 12288 and path.read_bytes() == original_catalog
        assert post(data(red[:20]))[0] == 400
        assert post({"key": key, "data": "%%%not-base64"})[0] == 400
        assert post({"key": "NUL", "data": data(red)["data"]})[0] == 400
        for url in ["http://127.0.0.1:10/local", "http://images.igdb.com/igdb/image/upload/t_cover_big_2x/sample.png",
                    "https://images.igdb.com/igdb/image/upload/t_cover_big_2x/a.png?other=1"]:
            assert post({"key": key, "url": url})[0] == 400
        assert image.read_bytes() == red
        with deny_replacement(image):
            assert post(data(blue))[0] == 400
        assert image.read_bytes() == red and list(image.parent.iterdir()) == [image]

        name = "PiuLink Cover Upload QA"
        entry = {"name":name, "index":-1, "image-path":str(image)}
        assert request(None, port + 1, "/api/apps", headers, json.dumps(entry).encode())[0] == 200
        status, body = request(None, port + 1, "/api/apps", headers)
        assert status == 200
        index = next(i for i,a in enumerate(json.loads(body)["apps"]) if a["name"] == name)
        cover = f"/api/covers/{index}"
        assert request(None, port + 1, cover, headers) == (200, red)
        status, body = request("client", port - 5, "/applist", {})
        assert status == 200
        apps = ElementTree.fromstring(body).findall("App")
        app_id = next(app.findtext("ID") for app in apps if app.findtext("AppTitle") == name)
        asset = f"/appasset?appid={app_id}"
        assert request("client", port - 5, asset, {}) == (200, red)

        status, result, _ = post(data(blue))
        assert status == 200 and json.loads(result) == response
        assert image.read_bytes() == blue and list(image.parent.iterdir()) == [image]
        assert request(None, port + 1, cover, headers) == (200, blue)
        assert request("client", port - 5, asset, {}) == (200, blue)
        default_image = (Path(__file__).resolve().parents[2] / "assets/box.png").read_bytes()
        assert request("client", port - 5, "/appasset?appid=0", {}) == (200, default_image)
        assert request(None, port + 1, "/api/covers/999", headers)[0] == 400
        assert request(None, port + 1, cover, {})[0] == 401
    finally:
        if server.poll() is None:
            server.terminate()
        server.wait(10)
        path.write_bytes(original_catalog)
    assert (profile / "state.json").read_bytes() == identity
    print("Authenticated cover upload, paired reads, size limits, provider rejection and Windows rollback passed.")
