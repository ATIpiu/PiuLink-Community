"""Compare the native capture workers on a stationary and moving Windows output."""
import argparse
import ctypes
from ctypes import wintypes
import json
from pathlib import Path
import statistics
import subprocess
import threading
import time
import tkinter as tk

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("before", type=Path)
p.add_argument("after", type=Path)
p.add_argument("result", type=Path)
p.add_argument("--index", type=int, required=True, help="DXGI output index on adapter 0")
p.add_argument("--point", type=int, nargs=2, required=True, help="Physical pixel on the test monitor")
args = p.parse_args()
user = ctypes.windll.user32
user.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
user.MonitorFromPoint.argtypes = (wintypes.POINT, wintypes.DWORD)
user.MonitorFromPoint.restype = wintypes.HANDLE
user.GetAncestor.argtypes = (wintypes.HWND, wintypes.UINT)
user.GetAncestor.restype = wintypes.HWND
user.SetWindowPos.argtypes = (
    wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT,
)


class MonitorInfo(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("bounds", wintypes.RECT), ("work", wintypes.RECT), ("flags", wintypes.DWORD)]


monitor = user.MonitorFromPoint(wintypes.POINT(*args.point), 0)
if not monitor:
    raise ValueError("The test point is outside the desktop")
info = MonitorInfo(size=ctypes.sizeof(MonitorInfo))
user.GetMonitorInfoW.argtypes = (wintypes.HANDLE, ctypes.POINTER(MonitorInfo))
if not user.GetMonitorInfoW(monitor, ctypes.byref(info)):
    raise ctypes.WinError()
rect = info.bounds
root = tk.Tk()
root.overrideredirect(True)
canvas = tk.Canvas(root, background="#232b39", highlightthickness=0)
canvas.pack(fill="both", expand=True)
marker = canvas.create_rectangle(32, 64, 420, 340, fill="#4dad99", outline="")
root.update()
window = user.GetAncestor(root.winfo_id(), 2)
if not user.SetWindowPos(window, wintypes.HWND(-1), rect.left, rect.top,
                         rect.right - rect.left, rect.bottom - rect.top, 0x10):
    root.destroy()
    raise ctypes.WinError()


def measure(exe, source, motion):
    stamps, alerts = [], []
    root.update()
    exe = exe.resolve()
    with subprocess.Popen(
        [exe, "--nvenc", source, str(args.index), str(monitor), "1280", "720", "60/1", "2", "1", "8000", "1"],
        cwd=exe.parent, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE, text=True, errors="replace", creationflags=subprocess.CREATE_NO_WINDOW,
    ) as child:
        def read():
            for line in child.stderr:
                if line.startswith("PLFRAME "):
                    stamps.append(int(line.split()[3]))
                else:
                    alerts.append(line.strip())

        reader = threading.Thread(target=read)
        reader.start()
        start = time.monotonic()
        try:
            while (elapsed := time.monotonic() - start) < 5.5:
                if child.poll() is not None:
                    raise RuntimeError(alerts)
                if motion:
                    offset = round(elapsed * 600) % 1000
                    canvas.coords(marker, 32 + offset, 64, 420 + offset, 340)
                root.update()
                time.sleep(0.010)
        finally:
            if child.poll() is None:
                child.terminate()
            child.wait(timeout=5)
            reader.join(timeout=5)
    stamps = [stamp for stamp in stamps if stamp >= 500_000]
    if len(stamps) < 80:
        raise RuntimeError((source, len(stamps), alerts))
    intervals = [(right - left) / 1000 for left, right in zip(stamps, stamps[1:])]
    return {
        "frames": len(stamps),
        "fps": round(1000 / statistics.mean(intervals), 2),
        "p95_ms": round(statistics.quantiles(intervals, n=20)[18], 2),
    }


try:
    results = {}
    for source, motion in (("wgc", False), ("wgc", True), ("ddx", False), ("ddx", True)):
        label = source + ("-moving" if motion else "-stationary")
        results[label] = {name: measure(exe, source, motion)
                          for name, exe in (("before", args.before), ("after", args.after))}
        print(label, results[label], flush=True)
    args.result.write_text(json.dumps(results, indent=2) + "\n")
finally:
    root.destroy()
