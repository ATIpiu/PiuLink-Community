"""Replay one case against an isolated real stream, using its private loopback control."""

import base64
import http.client
import json
import os
import ssl
import sys


def main(request, owner, output):
    env = os.environ
    body = dict(
        action="capture",
        ready=True,
        requestId=env["PIULINK_TEST_LEASE"]
        if request == "active"
        else "00000000-0000-0000-0000-000000000000",
        owner=env["PIULINK_TEST_OWNER"] if owner == "paired" else "0" * 64,
        output="00000000-0000-0000-0000-000000000000"
        if output == "unavailable"
        else env["PIULINK_TEST_" + output.upper()],
    )
    tls = ssl.create_default_context(cafile=env["PIULINK_TEST_CERT"])
    tls.check_hostname = False
    auth = base64.b64encode(("qa:" + env["PIULINK_TEST_PASSWORD"]).encode()).decode()
    conn = http.client.HTTPSConnection(
        "127.0.0.1", int(env["PIULINK_TEST_ADMIN_PORT"]), context=tls, timeout=8
    )
    try:
        conn.request(
            "POST",
            "/api/piulink/prepared",
            json.dumps(body),
            {"Authorization": "Basic " + auth, "Content-Type": "application/json"},
        )
        res = conn.getresponse()
        reply = json.loads(res.read())
        if (
            res.status == 200
            and reply.get("status") is True
            and reply.get("output") == body["output"]
        ):
            print(1)
        elif res.status == 400 and reply.get("status") is False:
            print(0)
        else:
            raise ValueError("unexpected response to live capture request")
    finally:
        conn.close()


if __name__ == "__main__":
    main(*sys.argv[1:])
