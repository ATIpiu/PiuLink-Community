"""Sample a controlled gray chart through the previous or current capture worker."""
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import subprocess
import sys
import time


implementation, method, index, scenario = sys.argv[1:]
reference = implementation == "previous"
ffmpeg = Path(os.environ["PIULINK_CAPTURE_QA_FFMPEG"])
helper = Path(os.environ["PIULINK_CAPTURE_QA_HELPER"])
monitor = json.loads(os.environ["PIULINK_CAPTURE_QA_MONITORS"])[int(index)]


def capture_command(invalid=False):
    handle, x, y, w, h = monitor
    if method == "wgc":
        if reference:
            source = f"gfxcapture=hmonitor={handle}:width=1280:height=720:resize_mode=scale_aspect:output_fmt=bgra"
            return [ffmpeg, "-v", "error", "-f", "lavfi", "-i", source,
                    "-vf", "hwdownload,format=bgra,scale=out_range=tv", "-frames:v", "1",
                    "-pix_fmt", "nv12", "-f", "rawvideo", "pipe:1"], 1280, 720, 1
        return [helper, index, "1280", "720", "30/1", "2", str(handle), "--wgc"], 1280, 720, 1
    if reference:
        return [ffmpeg, "-v", "error", "-f", "gdigrab", "-draw_mouse", "1", "-framerate", "30",
                "-video_size", f"{w}x{h}", "-offset_x", str(30000 if invalid else x), "-offset_y",
                str(y), "-i", "desktop", "-frames:v", "1", "-pix_fmt", "bgra",
                "-f", "rawvideo", "pipe:1"], w, h, 4
    return [helper, "--gdi", str(0 if invalid else handle), str(w), str(h), "30/1"], w, h, 4


if scenario in ("invalid", "recover"):
    argv, *_ = capture_command(invalid=True)
    invalid_result = subprocess.run(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=12)
    assert invalid_result.returncode, "invalid GDI output produced a frame"
    print("rejected")
    if scenario == "invalid":
        sys.exit(0)

def read_frame():
    argv, width, height, pixel = capture_command()
    length = width * height * pixel
    with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as process:
        try:
            data = process.stdout.read(length)
        finally:
            process.kill()
            process.wait(timeout=8)
    assert len(data) == length, f"capture returned {len(data)} bytes instead of {length}"
    return data, width, height, pixel


if scenario == "cursor":
    user = ctypes.windll.user32
    user.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    _, x, y, w, h = monitor
    left = (w * 13 // 32, h // 3)
    right = (w * 29 // 64, h // 3)

    def read_at(point):
        expected = (x + point[0], y + point[1])
        for _ in range(4):
            assert user.SetPhysicalCursorPos(*expected)
            time.sleep(.05)
            observed = wintypes.POINT()
            assert user.GetPhysicalCursorPos(ctypes.byref(observed))
            if (observed.x, observed.y) != expected:
                continue
            frame = read_frame()[0]
            assert user.GetPhysicalCursorPos(ctypes.byref(observed))
            if (observed.x, observed.y) == expected:
                return frame
        raise RuntimeError("pointer moved before the fixture acquired a frame")

    before, after = read_at(left), read_at(right)

    def patch(frame, point):
        px, py = point
        return [frame[(row * w + column) * 4] for row in range(py - 8, py + 43)
                for column in range(px - 8, px + 43)]

    old_pointer, cleared = patch(before, left), patch(after, left)
    empty, moved_pointer = patch(before, right), patch(after, right)
    changes = (sum(a != b for a, b in zip(old_pointer, cleared)),
               sum(a != b for a, b in zip(moved_pointer, empty)))
    moved = len(set(cleared)) == 1 and cleared == empty and min(changes) > 4
    print("cursor moved, old pixels restored" if moved else "cursor misplaced or stale")
    if not reference:
        assert moved, f"Rust pointer changes: {changes}, old and new background match: {cleared == empty}"
    sys.exit(0)

data, width, height, pixel = read_frame()
values = [data[(height // 2 * width + width * (2 * i + 1) // 16) * pixel] for i in range(8)]
assert all(a < b for a, b in zip(values, values[1:])), f"gray chart not visible: {values}"
print(f"{width}x{height}: " + " ".join(map(str, values)))
