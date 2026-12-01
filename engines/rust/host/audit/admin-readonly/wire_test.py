"""Check the read-only native management endpoints on a disposable Windows Host."""
import json
import time
from xml.etree import ElementTree


def check(profile, port, request, launch, authorization, expected_version):
    config = profile / "sunshine.conf"
    previous = config.read_bytes() if config.exists() else None
    identity = (profile / "state.json").read_bytes()
    routes = ("/api/configLocale", "/api/vigembus/status")
    version = tuple(map(int, expected_version.split(".")[:2])) if expected_version else ()
    expected_driver = {
        "installed": bool(expected_version),
        "version": expected_version,
        "version_compatible": version >= (1, 17),
        "packaged_version": "1.21.442.0",
    }

    def get(route, header=authorization):
        headers = {"Authorization": header} if header else {}
        code, body = request(None, port + 1, route, headers)
        return code, json.loads(body)

    try:
        for settings, locale in (("", "en"), ("locale = zh_TW\n", "zh_TW"), ("locale = unsupported\n", "en")):
            config.write_text(settings, encoding="utf-8")
            server = launch()
            try:
                for _ in range(60):
                    if server.poll() is not None:
                        raise RuntimeError("test Host exited before management was ready")
                    try:
                        assert get(routes[0]) == (200, {"status": True, "locale": locale})
                        break
                    except ConnectionRefusedError:
                        time.sleep(.1)
                else:
                    raise RuntimeError("read-only management did not become ready")
                assert get(routes[1]) == (200, expected_driver)
                for route in routes:
                    assert get(route, "") == (401, {"status": False})
                    assert get(route, "Basic invalid") == (401, {"status": False})
                    code, xml = request("client", port - 5, route, {"Authorization": authorization})
                    assert code == 200 and ElementTree.fromstring(xml).get("status_code") == "404"
            finally:
                if server.poll() is None:
                    server.terminate()
                server.wait(10)
            assert config.read_text(encoding="utf-8") == settings
            assert (profile / "state.json").read_bytes() == identity
    finally:
        if previous is None:
            config.unlink(missing_ok=True)
        else:
            config.write_bytes(previous)
    print("Read-only management, locale fallback, actual driver metadata and credentials passed.")
