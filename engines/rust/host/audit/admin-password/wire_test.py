"""Exercise password rotation and rollback through the Windows HTTPS listener."""

import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import ctypes
from ctypes import wintypes
import hashlib
import json
import secrets
import shutil
from threading import Barrier
import time


@contextmanager
def prevent_replacement(path):
    # Open for reading with read/write sharing and no FILE_SHARE_DELETE.
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    open_file = kernel.CreateFileW
    open_file.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                          wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
    open_file.restype = wintypes.HANDLE
    close_file = kernel.CloseHandle
    close_file.argtypes = (wintypes.HANDLE,)
    close_file.restype = wintypes.BOOL
    handle = open_file(str(path), 0x80000000, 3, None, 3, 0, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        close_file(handle)


def basic(user, password):
    return "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()


def check(profile, port, request, launch, current_header):
    admin = port + 1
    path = profile / "state.json"
    original = path.read_bytes()
    user, prior = base64.b64decode(current_header.removeprefix("Basic ")).decode().split(":", 1)
    candidate = "colon:" + secrets.token_hex(12)
    change = {"currentUsername": user.upper(), "currentPassword": prior, "newUsername": "next",
              "newPassword": candidate, "confirmNewPassword": candidate}

    def send(body, auth=current_header, **headers):
        if auth is not None:
            headers["Authorization"] = auth
        headers.setdefault("Content-Type", "application/json; charset=utf-8")
        status, response = request(None, admin, "/api/password", headers, json.dumps(body))
        return status, json.loads(response)

    def csrf(auth):
        status, response = request(None, admin, "/api/csrf-token", {"Authorization": auth})
        assert status == 200
        return json.loads(response)["csrf_token"]

    def paired():
        status, body = request("client", port - 5, "/serverinfo?uniqueid=qa", {})
        assert status == 200 and b"<PairStatus>1</PairStatus>" in body

    @contextmanager
    def server(auth, expected=200, directory=profile):
        proc = launch(directory)
        try:
            for _ in range(60):
                if proc.poll() is not None:
                    raise RuntimeError("Password fixture Host exited before it became ready")
                try:
                    status, _ = request(None, admin, "/api/clients/list", {"Authorization": auth})
                    assert status == expected
                    break
                except ConnectionRefusedError:
                    time.sleep(.1)
            else:
                raise RuntimeError("Password fixture Host did not become ready")
            yield
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)

    with server(current_header):
        token = csrf(current_header)
        assert send(change, None)[0] == 401
        assert send(change, basic(user, "incorrect"))[0] == 401
        assert send(change, Origin="https://example.invalid", **{"X-CSRF-Token": token})[0] == 403
        assert send(change, **{"X-CSRF-Token": "wrong"})[0] == 400
        assert send(change, **{"Content-Type": "text/plain"})[1]["error"] == "Content type mismatch"
        for body, error in (
            ({**change, "currentPassword": "incorrect"}, "Invalid Current Credentials"),
            ({**change, "confirmNewPassword": "mismatch"}, "Password Mismatch"),
            ({**change, "newUsername": "cannot:log-in"}, "Invalid Username"),
            ({**change, "newPassword": 5}, "Invalid password request"),
            (list(change.values()), "Invalid password request"),
        ):
            assert send(body, **{"X-CSRF-Token": token}) == (
                400, {"status": False, "status_code": 400, "error": error})
        assert path.read_bytes() == original

        with prevent_replacement(path):
            assert send(change) == (400, {"status": False, "status_code": 400, "error": "Could not save credentials"})
            assert path.read_bytes() == original
            assert request(None, admin, "/api/clients/list", {"Authorization": current_header})[0] == 200
            paired()

        assert send(change, **{"X-CSRF-Token": token}) == (200, {"status": True})
        next_header = basic("next", candidate)
        assert request(None, admin, "/api/clients/list", {"Authorization": current_header})[0] == 401
        assert request(None, admin, "/api/clients/list", {"Authorization": next_header})[0] == 200
        persisted = json.loads(path.read_bytes())
        assert persisted["root"] == json.loads(original)["root"]
        assert persisted["username"] == "next"
        assert len(persisted["salt"]) == 16 and persisted["salt"] != json.loads(original)["salt"]
        expect = hashlib.sha256((candidate + persisted["salt"]).encode()).digest()[::-1].hex().upper()
        assert persisted["password"] == expect and candidate.encode() not in path.read_bytes()
        paired()

        barrier = Barrier(2)

        def race(new_password):
            body = {"currentUsername": "next", "currentPassword": candidate,
                    "newPassword": new_password, "confirmNewPassword": new_password}
            barrier.wait(timeout=3)
            return send(body, next_header)[0], new_password

        stale = {"currentUsername": "next", "currentPassword": candidate,
                 "newPassword": "unused", "confirmNewPassword": "unused"}
        assert send(stale, next_header, **{"X-CSRF-Token": token})[1]["error"] == "Invalid CSRF token"
        with ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(race, (secrets.token_hex(12), secrets.token_hex(12))))
        successes = [basic("next", password) for status, password in outcomes if status == 200]
        assert len(successes) == 1 and all(status in (200, 400, 401) for status, _ in outcomes)
        assert request(None, admin, "/api/clients/list", {"Authorization": next_header})[0] == 401
        winner = successes[0]
        assert request(None, admin, "/api/clients/list", {"Authorization": winner})[0] == 200

    with server(winner):
        assert request(None, admin, "/api/clients/list", {"Authorization": current_header})[0] == 401
        paired()
    assert json.loads(path.read_bytes())["root"] == json.loads(original)["root"]

    managed = profile / "PiuLink" / "RustHost"
    managed.mkdir(parents=True)
    for name in ("state.json", "host.pem", "host-key.pem"):
        shutil.copyfile(profile / name, managed / name)
    before = (managed / "state.json").read_bytes()
    with server(winner, directory=managed):
        _, winner_secret = base64.b64decode(winner.removeprefix("Basic ")).decode().split(":", 1)
        blocked = {**change, "currentUsername": "next", "currentPassword": winner_secret}
        assert send(blocked, winner)[0] == 409
        assert (managed / "state.json").read_bytes() == before
        paired()

    unmanaged = {"root": json.loads(original)["root"]}
    path.write_text(json.dumps(unmanaged), encoding="utf-8")
    with server(current_header, expected=401):
        assert send(change)[0] == send(change, None)[0] == 401
        assert json.loads(path.read_bytes()) == unmanaged
        paired()
    path.write_bytes(original)
    print("Windows HTTPS password rotation, contention rollback, concurrent changes, restart, managed guard and existing paired TLS passed.")
