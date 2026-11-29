"""Run locally configured applications against a disposable Windows engine and paired client."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import sys
import time
from urllib.parse import urlencode
from uuid import uuid4
from xml.etree import ElementTree

def check(profile, port, request, authorization):
    path = profile / "apps.json"
    default = path.read_bytes()
    title = "Lifecycle QA"
    directory = profile / "working directory"
    directory.mkdir()
    helper = directory / "fixture.py"
    helper.write_text("""
import json, os, sys, subprocess, time
from pathlib import Path
label = sys.argv[1]
with Path("events.jsonl").open("a", encoding="utf8") as f:
    f.write(json.dumps([label, os.getpid(), os.getenv("SUNSHINE_APP_NAME"), os.getenv("SUNSHINE_CLIENT_WIDTH"), os.getenv("QA_VALUE")]) + "\\n")
print("log " + label, flush=True)
if label == "fail": sys.exit(7)
if label == "main":
    subprocess.Popen([sys.executable, __file__, "child"], stdout=sys.stdout, stderr=sys.stderr)
if label in ("main","child"): time.sleep(100)
""")
    def command(label):
        return subprocess.list2cmdline([str(Path(sys.executable).with_name("pythonw.exe")), str(helper), label])
    config = {"env":{"QA_VALUE":"configured"}, "apps":[{
        "name":title, "cmd":command("main"), "working-dir":str(directory), "output":str(directory / "out.txt"),
        "prep-cmd":[{"do":command("first"), "undo":command("undo-first")},
                    {"do":command("fail"), "undo":command("undo-second")}],
        "exit-timeout":0, "wait-all":True, "auto-detach":False,
    }]}
    env = config["env"]
    env.update(GLOBAL_BEFORE=command("global"), GLOBAL_UNDO=command("undo-global"),
               GLOBAL_SECOND=command("fail"), GLOBAL_SECOND_UNDO=command("undo-global-second"))
    owner = hashlib.sha256(ssl.PEM_cert_to_DER_cert((profile / "client.pem").read_text())).hexdigest()
    def endpoint(route):
        return ElementTree.fromstring(request("client",port-5,route,{})[1])
    def state():
        return json.loads(request(None,port+1,"/api/piulink/state",{"Authorization":authorization})[1])
    def post(route, obj):
        return request(None,port+1,route,{"Authorization":authorization},json.dumps(obj).encode())[0]
    def connect(resume=False):
        lease = str(uuid4())
        assert post("/api/piulink/device-access",dict(action="arm",address="127.0.0.1",requestId=lease,owner=owner)) == 200
        data = dict(mode="1280x720x30", requestId=lease, owner=owner)
        for ready in (False, True):
            assert post("/api/piulink/prepared",dict(data,ready=ready)) == 200
        query = dict(corever=1, mode=data["mode"], piulinkPrepared=lease, rikey=secrets.token_hex(16), rikeyid=1)
        if not resume: query["appid"] = app_id
        return endpoint(("/resume?" if resume else "/launch?") + urlencode(query))
    def events():
        return [json.loads(row) for row in (directory/"events.jsonl").read_text(encoding="utf8").splitlines()]
    def wait_for(predicate, seconds=8):
        until = time.monotonic()+seconds
        while time.monotonic()<until:
            if predicate(): return
            time.sleep(.05)
        raise AssertionError("timed out waiting for the application")
    try:
        path.write_text(json.dumps(config))
        app_id = int(endpoint("/applist").findtext("App/ID"))
        assert connect().findtext("gamesession") == "0"
        wait_for(lambda: state()["currentApplicationId"] == 0)
        assert [r[0] for r in events()] == ["global","fail","undo-global"]
        (directory/"events.jsonl").unlink()
        app = config["apps"][0]
        env["GLOBAL_SECOND"] = command("global-second")
        path.write_text(json.dumps(config))
        assert connect().findtext("gamesession") == "0"
        wait_for(lambda: state()["currentApplicationId"] == 0)
        assert [r[0] for r in events()] == ["global","global-second","first","fail","undo-first","undo-global-second","undo-global"]
        (directory/"events.jsonl").unlink()
        app["exclude-global-prep-cmd"] = True
        path.write_text(json.dumps(config))
        assert connect().findtext("gamesession") == "0"
        wait_for(lambda: state()["currentApplicationId"] == 0)
        assert [r[0] for r in events()] == ["first","fail","undo-first"]
        (directory/"events.jsonl").unlink()
        app["exclude-global-prep-cmd"] = False
        app["prep-cmd"][1]["do"] = command("second")
        app["prep-cmd"].append({"undo":command("undo-only")})
        app["detached"] = [command("detached"), "missing-qa-program.exe"]
        path.write_text(json.dumps(config))
        assert connect().findtext("gamesession") == "1"
        wait_for(lambda: any(e[0] == "child" for e in events()))
        assert state()["currentApplicationId"] == app_id
        assert request(None,port+1,"/api/apps/close",{"Authorization":authorization,
                       "Origin":"https://example.invalid"},b"{}")[0] == 403
        assert post("/api/apps/close",{}) == 409
        # The transport times out while the application and its children remain alive.
        time.sleep(36)
        assert state()["currentApplicationId"] == app_id
        assert connect(resume=True).findtext("resume") == "1"
        assert endpoint("/cancel").findtext("cancel") == "1"
        wait_for(lambda: state()["currentApplicationId"] == 0)
        assert post("/api/apps/close",{}) == 200
        rows = events()
        labels = [e[0] for e in rows]
        assert labels[:4] == ["global","global-second","first","second"]
        assert labels[-5:] == ["undo-only","undo-second","undo-first","undo-global-second","undo-global"]
        assert sorted(labels[4:-5]) == ["child","detached","main"]
        assert all(e[2:] == [title,"1280","configured"] for e in rows)
        log = (directory/"out.txt").read_text()
        missing = [label for label in labels if "log "+label not in log]
        assert not missing, ("missing redirected fixture output", missing, log)
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.OpenProcess.restype = ctypes.c_void_p
        for label, pid, *_ in rows:
            if label not in ("main","child"): continue
            handle = kernel.OpenProcess(0x100000, False, pid)
            if handle:
                try: assert kernel.WaitForSingleObject(ctypes.c_void_p(handle),0) == 0
                finally: kernel.CloseHandle(ctypes.c_void_p(handle))
        (directory/"events.jsonl").unlink()
        for key in ("cmd","prep-cmd","detached"):
            app.pop(key)
        path.write_text(json.dumps(config))
        assert connect().findtext("gamesession") == "1"
        assert [r[0] for r in events()] == ["global","global-second"]
        assert endpoint("/cancel").findtext("cancel") == "1"
        wait_for(lambda: state()["currentApplicationId"] == 0)
        assert [r[0] for r in events()] == ["global","global-second","undo-global-second","undo-global"]
        print("Global and local failure rollback, opt-out, resume and process-tree cleanup passed; desktop-only commands ran and were undone.")
    finally:
        endpoint("/cancel")
        path.write_bytes(default)
