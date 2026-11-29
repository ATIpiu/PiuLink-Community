"""Replay one case against an isolated real stream, using its private loopback control."""

import base64
import http.client
import json
import os
import ssl
import sys


def main(request, owner, action, *mode):
    env = os.environ
    body = dict(
        action="capture",
        ready=True,
        requestId=env["PIULINK_TEST_LEASE"]
        if request == "active"
        else "00000000-0000-0000-0000-000000000000",
        owner=env["PIULINK_TEST_OWNER"] if owner == "paired" else "0" * 64,

    )
    tls = ssl.create_default_context(cafile=env["PIULINK_TEST_CERT"])
    tls.check_hostname = False
    auth = base64.b64encode(("qa:" + env["PIULINK_TEST_PASSWORD"]).encode()).decode()
    def post(body):
        conn = http.client.HTTPSConnection(
            "127.0.0.1", int(env["PIULINK_TEST_ADMIN_PORT"]), context=tls, timeout=8
        )
        try:
            conn.request("POST", "/api/piulink/prepared", json.dumps(body),
                         {"Authorization": "Basic " + auth, "Content-Type": "application/json"})
            res = conn.getresponse()
            return res.status, json.loads(res.read())
        finally:
            conn.close()

    if mode:
        valid = dict(requestId=env["PIULINK_TEST_LEASE"], owner=env["PIULINK_TEST_OWNER"])
        assert post(dict(valid, action="resize-video", width=1280, height=720, fps=30))[0] == 200
        w, h, fps = map(int, mode)
        status, reply = post(dict(body, action="resize-video" if action == "resize" else "video-size",
                                  width=w, height=h, fps=fps))
        assert (status, reply["status"]) in ((200, True), (400, False))
        code, actual = post(dict(valid, action="video-size"))
        assert code == 200
        if reply["status"]:
            assert all(reply[field] == actual[field] for field in ("width", "height", "fps"))
        print(int(reply["status"]), actual["width"], actual["height"], actual["fps"])
    else:
        body["output"] = ("00000000-0000-0000-0000-000000000000" if action == "unavailable"
                          else env["PIULINK_TEST_" + action.upper()])
        status, reply = post(body)
        if (
            status == 200
            and reply.get("status") is True
            and reply.get("output") == body["output"]
        ):
            print(1)
        elif status == 400 and reply.get("status") is False:
            print(0)
        else:
            raise ValueError("unexpected response to live capture request")


if __name__ == "__main__":
    main(*sys.argv[1:])
