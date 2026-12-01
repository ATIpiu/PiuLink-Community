"""Test the device binaries locally and between a Wi-Fi tablet and a second Android device."""
import argparse
import ipaddress
import json
from pathlib import Path
import re
import secrets
import subprocess
from contextlib import contextmanager

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--sender", required=True, help="ADB serial of the Wi-Fi tablet")
p.add_argument("--receiver", required=True, help="ADB serial of the second device")
p.add_argument("--binaries", type=Path, required=True)
p.add_argument("--receipt", type=Path, required=True)
a = p.parse_args()
if a.sender == a.receiver:
    p.error("supply two distinct devices")


def adb(serial, *cmd):
    return subprocess.check_output(["adb", "-s", serial, *cmd], encoding="utf-8", timeout=30).strip()


@contextmanager
def device_probe(serial):
    abi = adb(serial, "shell", "getprop", "ro.product.cpu.abi")
    folder = adb(serial, "shell", "mktemp", "-d", "/data/local/tmp/piulink-control-XXXXXXXX")
    if not re.fullmatch(r"/data/local/tmp/piulink-control-[A-Za-z0-9]{8}", folder):
        raise RuntimeError("unexpected test directory")
    path = folder + "/probe"
    try:
        adb(serial, "push", str(a.binaries / ("control-send-" + abi)), path)
        adb(serial, "shell", "chmod", "700", path)
        yield path
    finally:
        adb(serial, "shell", "rm", "-f", path)
        adb(serial, "shell", "rmdir", folder)


with device_probe(a.sender) as sender, device_probe(a.receiver) as receiver:
    wifi = adb(a.sender, "shell", "ip", "-o", "-4", "addr", "show", "wlan0")
    address = ipaddress.IPv4Address(re.search(r"\binet (\S+?)/", wifi)[1])
    if not address.is_private or address.is_loopback:
        raise RuntimeError("expected a private Wi-Fi address on the sender")
    results = {"sender_loopback": adb(a.sender, "shell", sender),
               "receiver_loopback": adb(a.receiver, "shell", receiver)}
    args = [str(address), str(49152 + secrets.randbelow(16000)), secrets.token_hex(16)]
    with subprocess.Popen(["adb", "-s", a.sender, "shell", sender, "send", *args],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8") as remote:
        # ENet retries its connect request while the sender binds the Wi-Fi socket.
        receiver_run = subprocess.run(["adb", "-s", a.receiver, "shell", receiver, "receive", *args],
                                      capture_output=True, encoding="utf-8", timeout=30)
        sender_log = remote.communicate(timeout=30)[0]
        results["sender_lan"] = sender_log.strip()
        results["receiver_lan"] = (receiver_run.stdout + receiver_run.stderr).strip()
        results["passed"] = remote.returncode == receiver_run.returncode == 0
    a.receipt.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(results, indent=2))
    if not results["passed"]:
        raise SystemExit(1)
