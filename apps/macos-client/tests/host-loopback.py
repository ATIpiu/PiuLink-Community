"""Smoke-test a packaged macOS PiuLink Host with its bundled Rust Client."""

import argparse
from array import array
from collections import deque
import http.client
import json
import math
import os
from pathlib import Path
import queue
import re
import secrets
import signal
import subprocess
import tempfile
import threading
import time
import uuid
import wave
import xml.etree.ElementTree as ET


class Process:
    def __init__(self, args, environment, directory):
        self.process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.STDOUT, text=True, errors="replace", env=environment,
                                        start_new_session=True, cwd=directory)
        self.directory = directory.resolve()
        self.log = None
        self.lines = queue.Queue()
        self.tail = deque(maxlen=30)
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        for line in self.process.stdout:
            line = line.rstrip()
            self.tail.append(line)
            if line.startswith("Redirecting log output to "):
                candidate = Path(line.removeprefix("Redirecting log output to ")).resolve()
                if candidate.parent == self.directory and re.fullmatch(r"Moonlight-\d+\.log", candidate.name):
                    self.log = candidate
            self.lines.put(line)
        self.lines.put(None)

    def log_lines(self):
        if self.log is None:
            return []
        try:
            return self.log.read_text(errors="replace").splitlines()
        except OSError:
            return []

    def expect(self, expression, timeout):
        deadline = time.monotonic() + timeout
        while (remaining := deadline - time.monotonic()) > 0:
            try:
                line = self.lines.get(timeout=min(remaining, 0.2))
                if line is not None and (match := re.search(expression, line)):
                    return match
            except queue.Empty:
                line = ""
            for recent in self.log_lines():
                if match := re.search(expression, recent):
                    return match
            if line is None:
                break
        raise RuntimeError(f"Did not observe {expression!r}.\n" + "\n".join([*self.tail, *self.log_lines()[-30:]]))

    def send(self, command):
        self.process.stdin.write(command + "\n")
        self.process.stdin.flush()

    def success(self, timeout):
        code = self.process.wait(timeout=timeout)
        self.reader.join(timeout=1)
        if code:
            raise RuntimeError(f"Process exited with {code}.\n" + "\n".join(self.tail))

    def close_mac_window(self):
        if self.process.poll() is not None:
            return
        # A native quit allows Qt to finish writing its portable paired identity.
        action = ("import AppKit; import Darwin; "
                  "let pid = pid_t(CommandLine.arguments.last!)!; "
                  "exit(NSRunningApplication(processIdentifier: pid)?.terminate() == true ? 0 : 1)")
        try:
            subprocess.run(["xcrun", "swift", "-e", action, str(self.process.pid)], check=True, timeout=12)
            self.process.wait(timeout=8)
        except (OSError, subprocess.SubprocessError):
            self.close()

    def close(self):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGTERM)
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--port", type=int, default=47989)
    parser.add_argument("--codec", choices=("h264", "hevc"), default="h264")
    parser.add_argument("--display-id", type=int, help="capture a specific active macOS display")
    parser.add_argument("--verify-audio", action="store_true", help="play a brief quiet test tone")
    parser.add_argument("--verify-device-management", action="store_true",
                        help="disable, re-enable, and revoke the temporary paired client")
    parser.add_argument("--verify-session-management", action="store_true",
                        help="check active-session details and disconnect the temporary stream")
    args = parser.parse_args()
    helpers = args.bundle.resolve() / "Contents/Helpers"
    host = helpers / "PiuLinkHost.app/Contents/MacOS"
    client = helpers / "PiuLinkStream.app/Contents/MacOS/PiuLinkStream"
    try:
        displays = json.loads(subprocess.check_output(
            [host / "PiuLinkCapture", "--list-displays"], timeout=8))
    except (OSError, subprocess.SubprocessError, ValueError):
        parser.error("Cannot enumerate the bundle's active displays.")
    if not isinstance(displays, list) or not displays:
        parser.error("No active desktop display. Unlock the Mac or run the headless Rust tests.")
    if args.display_id is not None and not any(
        isinstance(display, dict) and display.get("id") == args.display_id for display in displays
    ):
        parser.error("The requested display is not active.")
    endpoint = "127.0.0.1" if args.port == 47989 else f"127.0.0.1:{args.port}"
    processes = []
    with tempfile.TemporaryDirectory(prefix="piulink-loopback-") as temporary:
        home = Path(temporary)
        (home / "Library/Preferences").mkdir(parents=True)
        (home / "portable.dat").touch()
        env = dict(os.environ, HOME=temporary, CFFIXED_USER_HOME=temporary,
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   SDL_AUDIODRIVER="dummy")

        def launch(*command, qt_command=False):
            environment = dict(env, PIULINK_QT_HEADLESS="1") if qt_command else env
            process = Process(command, environment, home)
            processes.append(process)
            return process

        display = ["--display-id", str(args.display_id)] if args.display_id is not None else []
        server = launch(host / "PiuLinkHost", "--profile", home / "host", "--capture", host / "PiuLinkCapture",
                        "--bind", "127.0.0.1", "--port", str(args.port),
                        "--name", f"PiuLink Loopback {secrets.token_hex(4)}", *display)
        try:
            server.expect(r"^Host ready: ", 30)
            pin = f"{secrets.randbelow(10000):04d}"
            pairing = launch(client, "pair", "--pin", "stdin", endpoint, qt_command=True)
            pairing.send(pin)
            pairing.process.stdin.close()
            nonce = server.expect(r"Pairing request ([0-9A-Fa-f-]{36})\.", 35)[1]
            server.send(f"{nonce} {pin}")
            server.expect(r"^Client pairing verified: 127\.0\.0\.1", 20)
            # Qt displays a success dialog before it exits. Its background
            # preference writer persists the pinned certificate independently.
            time.sleep(2)
            if pairing.process.poll() is not None:
                pairing.success(1)
            pairing.close_mac_window()
            browser = launch(client, "list", endpoint, qt_command=True)
            browser.success(25)
            if any(line.strip() == "Desktop" for line in browser.tail):
                print("PIN pairing and authenticated Desktop listing passed", flush=True)
            else:
                print("PIN pairing passed. The Qt list command returned early; testing Desktop launch directly.",
                      flush=True)

            codec, expected_slice = ("HEVC", "HEVC") if args.codec == "hevc" else ("H.264", "AVC")
            def start_desktop():
                process = launch(client, "stream", endpoint, "Desktop", "--720", "--fps", "30",
                                 "--video-codec", codec, "--display-mode", "windowed", "--no-quit-after",
                                 qt_command=True)
                server.expect(r"^Streaming to ", 40)
                process.expect(r"Received first video packet", 20)
                process.expect(f"Rust Annex B first reference slice: {expected_slice}", 20)
                return process

            playback = start_desktop()
            print(f"Loopback Client received and parsed the bundled Rust Host's {codec} desktop stream", flush=True)
            if args.verify_audio:
                tone = home / "loopback-tone.wav"
                frames = array("h", (
                    int(500 * math.sin(2 * math.pi * frequency * sample / 48000))
                    for sample in range(48000 * 2)
                    for frequency in (719, 1193)
                ))
                with wave.open(str(tone), "wb") as output:
                    output.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
                    output.writeframes(frames.tobytes())
                subprocess.run(["/usr/bin/afplay", tone], check=True, timeout=5)
                playback.expect(r"Received first audio packet", 12)
                print("Loopback Client received system audio packets", flush=True)

            if args.verify_session_management:
                def session_reply(command, target=""):
                    request = str(uuid.uuid4())
                    server.send(f"{command} {request} {target}".rstrip())
                    return json.loads(server.expect(rf"^Session reply {request} (.+)$", 12)[1])

                overview = session_reply("session")
                active = overview.get("session")
                if not overview.get("ok") or active is None or active["phase"] != "streaming":
                    raise RuntimeError(f"Host did not report the live stream: {overview}")
                stale = session_reply("disconnect-session", str(uuid.uuid4()))
                if stale.get("ok") or session_reply("session").get("session") != active:
                    raise RuntimeError("A stale disconnect request affected the current stream")
                stopped = session_reply("disconnect-session", active["id"])
                if not stopped.get("ok") or stopped.get("session") is not None:
                    raise RuntimeError(f"Host did not disconnect the selected session: {stopped}")
                playback.close()
                playback = start_desktop()
                restarted = session_reply("session").get("session")
                if not restarted or restarted["id"] == active["id"]:
                    raise RuntimeError("The next stream did not receive its own session ID")
                print("Session overview, stale disconnect protection, and reconnect passed", flush=True)

            if args.verify_device_management:
                def devices(command, target=""):
                    request = str(uuid.uuid4())
                    server.send(f"{command} {request} {target}".rstrip())
                    response = json.loads(server.expect(rf"^Device reply {request} (.+)$", 12)[1])
                    if not response.get("ok"):
                        raise RuntimeError(f"Host rejected {command}: {response}")
                    return response["devices"]

                def require_idle():
                    connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=5)
                    try:
                        connection.request("GET", "/serverinfo")
                        info = ET.fromstring(connection.getresponse().read())
                    finally:
                        connection.close()
                    if info.findtext("currentgame") != "0":
                        raise RuntimeError("Host still reports an active stream after device access changed")

                paired = devices("devices")
                if len(paired) != 1 or paired[0].get("enabled") is not True:
                    raise RuntimeError("Expected one enabled device after PIN pairing")
                device = paired[0]["id"]
                disabled = devices("device-enabled", f"{device} false")
                if disabled != [dict(paired[0], enabled=False)]:
                    raise RuntimeError("Host did not preserve the disabled pairing")
                require_idle()
                playback.close()
                if devices("device-enabled", f"{device} true") != paired:
                    raise RuntimeError("Host did not re-enable the original pairing")
                start_desktop()
                if devices("unpair", device):
                    raise RuntimeError("Host retained the revoked pairing")
                require_idle()
                print("Device disable, re-enable, and revoke passed on live loopback streams", flush=True)
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            raise RuntimeError(f"{error}\nHost log:\n" + "\n".join(server.tail)) from error
        finally:
            for process in reversed(processes[1:]):
                process.close()
            try:
                if server.process.poll() is None:
                    server.send("quit")
                    server.success(8)
            finally:
                server.close()


if __name__ == "__main__":
    main()
