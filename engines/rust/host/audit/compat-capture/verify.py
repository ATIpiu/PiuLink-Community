"""Record and replay actual Windows capture on a temporary chart on each monitor."""
import argparse
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import tkinter as tk

parser = argparse.ArgumentParser()
for name in ("ffmpeg", "helper", "rust-anything", "output"):
    parser.add_argument("--" + name, required=True, type=Path)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="compat-", dir=args.output)).resolve()
shutil.copyfile(audit / "probe.py", work / "probe.py")

user = ctypes.windll.user32
user.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
user.GetAncestor.argtypes = (wintypes.HWND, wintypes.UINT)
user.GetAncestor.restype = wintypes.HWND
user.SetWindowPos.argtypes = (wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int,
                             ctypes.c_int, ctypes.c_int, wintypes.UINT)
MonitorProc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HANDLE, wintypes.HDC,
                                ctypes.POINTER(wintypes.RECT), wintypes.LPARAM)
monitors = []


@MonitorProc
def collect(handle, dc, bounds, data):
    rect = bounds.contents
    monitors.append((handle, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top))
    return True


assert user.EnumDisplayMonitors(None, None, collect, 0)
monitors.sort(key=lambda row: (row[1:3] != (0, 0), row[1], row[2]))
assert monitors and monitors[0][1:3] == (0, 0), "no active primary monitor"
original_cursor = wintypes.POINT()
assert user.GetCursorPos(ctypes.byref(original_cursor))
env = dict(os.environ, PIULINK_CAPTURE_QA_FFMPEG=str(args.ffmpeg.resolve()),
           PIULINK_CAPTURE_QA_HELPER=str(args.helper.resolve()),
           PIULINK_CAPTURE_QA_MONITORS=json.dumps(monitors))
tool = args.rust_anything.resolve()


def run(*command, check=True, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=check, timeout=110, **kwargs)


cases = [
    {"name": f"{method}-{n}-{scenario}", "args": [method, str(n), scenario]}
    for n in range(len(monitors))
    for method in ("wgc", "gdi")
    for scenario in (("capture",) if method == "wgc" else ("capture", "invalid", "recover"))
]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in cases))
root = tk.Tk()
root.withdraw()
try:
    for _, x, y, width, height in monitors:
        window = tk.Toplevel(root)
        window.overrideredirect(True)
        canvas = tk.Canvas(window, width=width, height=height, highlightthickness=0)
        canvas.pack()
        for i, value in enumerate((0, 16, 32, 64, 128, 192, 235, 255)):
            canvas.create_rectangle(i * width // 8, 0, (i + 1) * width // 8, height,
                                    fill="#" + f"{value:02x}" * 3, width=0)
        root.update()
        assert user.SetWindowPos(user.GetAncestor(window.winfo_id(), 2), wintypes.HWND(-1),
                                 x, y, width, height, 0x10 | 0x40)
    root.update()
    assert user.SetCursorPos(2, 2)
    time.sleep(.4)
    for row in cases:
        run(sys.executable, "-u", "probe.py", "previous", *row["args"], capture_output=True)
    run(tool, "app", "record", ".", "--no-traps", "--name", "compat-capture",
        "--inputs", "inputs.jsonl", "--", sys.executable, "-u", "probe.py", "previous")
    command = subprocess.list2cmdline([sys.executable, "-u", "probe.py", "current"])
    with (work / "replay.json").open("w", encoding="utf8") as report:
        run(tool, "app", "replay", ".", "--build", command, "--json", stdout=report)
    report = json.loads((work / "replay.json").read_text(encoding="utf8"))
    assert report["passed"] == report["total"] == len(cases) and not report["skipped"], report
    print(work / "replay.json")
    for n in range(len(monitors)):
        for implementation in ("previous", "current"):
            pointer = run(sys.executable, "-u", "probe.py", implementation, "gdi", str(n), "cursor",
                          capture_output=True, text=True, check=False)
            print(f"GDI pointer on output {n}, {implementation}: {pointer.stdout.strip() or pointer.stderr.strip()}")
            if implementation == "current":
                pointer.check_returncode()
finally:
    root.destroy()
    user.SetCursorPos(original_cursor.x, original_cursor.y)
