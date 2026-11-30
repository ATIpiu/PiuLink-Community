"""Exercise native HTTPS PIN submission and GameStream pairing on Windows loopback."""

import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import ssl
import subprocess
import tempfile
import time
from contextlib import contextmanager
from urllib.parse import urlencode
from uuid import uuid4
from xml.etree import ElementTree


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--openssl", required=True, type=Path)
    parser.add_argument("--port", required=True, type=int)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="PiuLink-pin-test-") as tmp:
        check(args, Path(tmp))


def check(args, root):
    profile = root / "profile"
    profile.mkdir()
    port = args.port
    env = dict(os.environ, LOCALAPPDATA=str(root), PIULINK_BIND_ADDRESS="127.0.0.1")
    openssl = args.openssl.resolve()
    log = root / "worker.log"

    def crypto(*command, data=None):
        return subprocess.run([openssl, *command], cwd=profile, input=data,
                              capture_output=True, check=True).stdout

    (profile / "openssl.cnf").write_text("[req]\ndistinguished_name=dn\n[dn]\n")
    for name, usage in [("host", "serverAuth"), ("client", "clientAuth"), ("other", "clientAuth")]:
        crypto("req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-config", "openssl.cnf",
               "-subj", f"/CN={name}", "-addext", "subjectAltName=IP:127.0.0.1", "-addext",
               f"extendedKeyUsage={usage}", "-keyout", f"{name}-key.pem", "-out", f"{name}.pem")
    tls = ssl.create_default_context(cafile=str(profile / "host.pem"))
    paired = ssl.create_default_context(cafile=str(profile / "host.pem"))
    paired.load_cert_chain(profile / "client.pem", profile / "client-key.pem")

    secret, salt = secrets.token_hex(16), secrets.token_hex(8)
    basic = "Basic " + base64.b64encode(f"qa:{secret}".encode()).decode()
    credential = hashlib.sha256((secret + salt).encode()).digest()[::-1].hex()
    state = profile / "state.json"
    initial = json.dumps({"username": "qa", "salt": salt, "password": credential,
                          "root": {"uniqueid": str(uuid4()), "named_devices": []}}).encode()
    state.write_bytes(initial)
    gate = root / "gated"
    gate.mkdir()
    standalone = root / "host.exe"
    gated = gate / "host.exe"
    for exe in (standalone, gated):
        shutil.copyfile(args.host.resolve(), exe)
    (gate / "piulink-device-access.required").touch()

    def request(conn, method, route, body=None, headers=None):
        try:
            conn.request(method, route, body=body, headers=headers or {})
            reply = conn.getresponse()
            return reply.status, dict(reply.getheaders()), reply.read()
        finally:
            conn.close()

    def admin(method, route, data=None, *, auth=True, more=None):
        headers = {"Authorization": basic} if auth else {}
        if data is not None:
            headers["Content-Type"] = "application/json; charset=utf-8"
            if not isinstance(data, bytes):
                data = json.dumps(data).encode()
        headers.update(more or {})
        status, fields, body = request(http.client.HTTPSConnection("127.0.0.1", port + 1, context=tls, timeout=4),
                                       method, route, data, headers)
        return status, fields, json.loads(body)

    def pin(data, **options):
        status, fields, reply = admin("POST", "/api/pin", data, **options)
        assert fields["Cache-Control"] == "no-store"
        if status == 200:
            assert fields["X-Frame-Options"] == "DENY"
        return status, reply["status"]

    def parse(reply):
        status, _, data = reply
        assert status == 200
        return ElementTree.fromstring(data)

    def pair_path(label, **query):
        return "/pair?" + urlencode({"uniqueid": label, **query})

    def clear(label, **query):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
        return parse(request(conn, "GET", pair_path(label, **query)))

    def secure(route):
        conn = http.client.HTTPSConnection("127.0.0.1", port - 5, timeout=3, context=paired)
        return parse(request(conn, "GET", route))

    def valid(root_node):
        return (root_node.attrib["status_code"], root_node.findtext("paired"))

    @contextmanager
    def host(exe, *extra):
        with log.open("wb") as output:
            proc = subprocess.Popen([exe, profile, str(port), "PIN audit", *extra], env=env,
                                    stdin=subprocess.DEVNULL, stdout=output, stderr=output)
            try:
                for _ in range(100):
                    assert proc.poll() is None, log.read_text(errors="replace")
                    try:
                        assert admin("GET", "/api/csrf-token")[0] == 200
                        break
                    except ConnectionRefusedError:
                        time.sleep(.05)
                else:
                    raise AssertionError("isolated Host never opened management TLS")
                yield
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=10)

    def begin(label, name="client"):
        pem = (profile / f"{name}.pem").read_bytes().hex()
        salt = secrets.token_bytes(16)
        query = dict(phrase="getservercert", salt=salt.hex(), clientcert=pem)
        previous = log.read_bytes().count(b"Pairing request ")
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
        conn.request("GET", pair_path(label, **query))
        for _ in range(100):
            if log.read_bytes().count(b"Pairing request ") == previous + 1:
                return conn, salt, query
            time.sleep(.025)
        conn.close()
        raise AssertionError("pairing request was never held")

    def held_cert(conn):
        try:
            resp = conn.getresponse()
            result = parse((resp.status, dict(resp.getheaders()), resp.read()))
            assert valid(result) == ("200", "1")
            assert bytes.fromhex(result.findtext("plaincert")) == (profile / "host.pem").read_bytes()
        finally:
            conn.close()

    def signature(cert):
        text = crypto("x509", "-in", cert, "-text", "-noout").decode()
        value = re.search(r"\n\s*Signature Value:\s*\r?\n((?:[ \t]+[0-9a-f:]+\r?\n)+)", text)
        return bytes.fromhex(value[1].replace(":", ""))

    def complete(label, salt, digits):
        key = hashlib.sha256(salt + digits.encode()).digest()[:16].hex()

        def aes(value, decrypt=False):
            return crypto("enc", "-aes-128-ecb", "-K", key, "-nopad", *(("-d",) if decrypt else ()), data=value)

        challenge, client_secret = secrets.token_bytes(16), secrets.token_bytes(16)
        result = clear(label, clientchallenge=aes(challenge).hex())
        assert valid(result) == ("200", "1")
        proof = aes(bytes.fromhex(result.findtext("challengeresponse")), decrypt=True)
        digest = hashlib.sha256(proof[32:] + signature("client.pem") + client_secret).digest()
        result = clear(label, serverchallengeresp=aes(digest).hex())
        assert valid(result) == ("200", "1")
        host_secret = bytes.fromhex(result.findtext("pairingsecret"))
        return (proof[:32] == hashlib.sha256(challenge + signature("host.pem") + host_secret[:16]).digest(),
                valid(clear(label, clientpairingsecret=(client_secret +
                      crypto("dgst", "-sha256", "-sign", "client-key.pem", data=client_secret)).hex())))

    synthetic_pin = f"{secrets.randbelow(10000):04d}"
    submitted = {"pin": synthetic_pin, "name": "Test 审核"}
    with host(standalone, "--local-pin-admin"):
        assert admin("GET", "/api/clients/list")[0] == 404
        assert pin(submitted) == (200, False)
        conn, salt, start = begin("eligible")
        try:
            second = {**start, "clientcert": (profile / "other.pem").read_bytes().hex()}
            assert valid(clear("second", **second)) == ("400", "0")
            assert valid(clear("eligible", clientchallenge="00" * 16)) == ("400", "0")
            assert pin(submitted, auth=False) == (401, False)
            assert pin(submitted, more={"Origin": "https://example.invalid"}) == (403, False)
            assert pin(submitted, more={"X-CSRF-Token": "invalid"}) == (400, False)
            assert pin(submitted, more={"Content-Type": "text/plain"}) == (400, False)
            for malformed in (b"{", [], {"pin": 1234}, {"pin": "123"}, {"pin": "00000"},
                              {"pin": "０１２３"}, {"pin": synthetic_pin, "name": None},
                              {"pin": synthetic_pin, "name": "a" * 321}):
                assert pin(malformed) == (400, False)
            assert state.read_bytes() == initial
            token = admin("GET", "/api/csrf-token")[2]["csrf_token"]
            assert pin(submitted, more={"X-CSRF-Token": token, "Origin": f"https://127.0.0.1:{port + 1}"}) == (200, True)
            held_cert(conn)
            assert pin(submitted) == (200, False)
            assert state.read_bytes() == initial
            wrong = f"{(int(synthetic_pin) + 1) % 10000:04d}"
            assert complete("eligible", salt, wrong) == (False, ("400", "0"))
            assert state.read_bytes() == initial
        finally:
            conn.close()
        conn, salt, _ = begin("pair")
        try:
            assert pin(submitted) == (200, True)
            held_cert(conn)
            assert complete("pair", salt, synthetic_pin) == (True, ("200", "1"))
        finally:
            conn.close()
        assert pin(submitted) == (200, False)
        assert valid(secure(pair_path("pair", phrase="pairchallenge"))) == ("200", "1")
        assert secure("/serverinfo?uniqueid=client").findtext("PairStatus") == "1"
        devices = json.loads(state.read_bytes())["root"]["named_devices"]
        assert len(devices) == 1 and devices[0]["name"] == submitted["name"]
        assert ssl.PEM_cert_to_DER_cert(devices[0]["cert"]) == ssl.PEM_cert_to_DER_cert(
            (profile / "client.pem").read_text())

    persisted = state.read_bytes()
    with host(standalone, "--local-pin-admin"):
        assert secure("/serverinfo?uniqueid=client").findtext("PairStatus") == "1"
        assert pin(submitted) == (200, False)
        assert state.read_bytes() == persisted

    state.write_bytes(initial)
    with host(gated):
        assert pin(submitted) == (200, False)
        assert valid(clear("refused", **start)) == ("403", "0")
        assert pin(submitted) == (200, False)
        assert state.read_bytes() == initial
        pem = (profile / "client.pem").read_text()
        owner = hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem)).hexdigest()
        assert admin("POST", "/api/piulink/device-access",
                     {"action": "enroll", "name": "Native", "certificate": pem, "owner": owner})[2] == {"status": True}
        assert secure("/serverinfo?uniqueid=client").findtext("PiuLinkDeviceAccess") == "1"
        assert secure("/serverinfo?uniqueid=client").findtext("PairStatus") == "1"
        assert valid(secure(pair_path("refused", phrase="pairchallenge"))) == ("403", "0")
    managed = root / "PiuLink" / "RustHost"
    managed.parent.mkdir()
    profile.rename(managed)
    for exe, directory, overrides in [(gated, managed, {}), (standalone, managed, {}),
                                      (standalone, root / "external", {"PIULINK_BIND_ADDRESS": "192.0.2.15"}),
                                      (standalone, root / "ipv6", {"PIULINK_BIND_ADDRESS": "::1"})]:
        proc = subprocess.run([exe, directory, str(port), "PIN audit", "--local-pin-admin"],
                              env={**env, **overrides}, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=5)
        assert proc.returncode and b"requires an ungated standalone loopback profile" in proc.stderr
    print("Windows PIN HTTPS authorization, single held request, proof, repeat, refusal, and preserved native access passed.")


if __name__ == "__main__":
    main()
