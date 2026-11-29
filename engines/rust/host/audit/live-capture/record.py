"""Record the patched Sunshine lease check with its original live_capture_t."""

import argparse
import itertools
import json
from pathlib import Path
import shutil
import subprocess

parser = argparse.ArgumentParser()
for key in ("source", "output", "rust-anything"):
    parser.add_argument("--" + key, type=Path, required=True)
parser.add_argument("--video-mode", action="store_true")
args = parser.parse_args()
work = args.output.resolve()
work.mkdir(parents=True, exist_ok=False)
source = args.source / "src"
audit = Path(__file__).resolve().parent
text = (source / "nvhttp.cpp").read_text(encoding="utf8")
start = text.index("bool switch_live_capture(")
end = text.index("\n  }", start) + 4
(work / "switch.inc").write_text(text[start:end], encoding="utf8")
shutil.copyfile(source / "live_capture.h", work / "live_capture.h")
start = text.index("bool live_video_mode(")
end = text.index("\n  }", start) + 4
(work / "mode.inc").write_text(text[start:end], encoding="utf8")
http = (source / "confighttp.cpp").read_text(encoding="utf8")
start = http.index("w < 320", http.index('bool resize = action == "resize-video"'))
end = http.index(" ||\n", start)
condition = http[start:end].rstrip()
assert condition.endswith("))")
(work / "invalid.inc").write_text(condition[:-2], encoding="utf8")
for name in ("original.cpp", "probe.py"):
    shutil.copyfile(audit / name, work / name)
(work / "CMakeLists.txt").write_text(
    "cmake_minimum_required(VERSION 3.20)\nproject(live_capture LANGUAGES CXX)\n"
    "add_executable(original original.cpp)\ntarget_compile_features(original PRIVATE cxx_std_20)\n"
)


def run(*cmd):
    subprocess.run(cmd, cwd=work, check=True)


run("cmake", "-S", ".", "-B", "build", "-A", "x64")
run("cmake", "--build", "build", "--config", "Release")
shutil.copyfile(work / "build/Release/original.exe", work / "original.exe")
rows = [
    {"name": "-".join(case), "args": list(case)}
    for case in itertools.product(
        ("active", "stale"),
        ("paired", "other"),
        ("primary", "secondary", "unavailable"),
    )
]
if args.video_mode:
    rows = [
        {"name": name, "args": [lease, owner, action, str(w), str(h), str(fps)]}
        for name, lease, owner, action, w, h, fps in [
            ("query", "active", "paired", "query", 0, 0, 0),
            ("stale-query", "stale", "paired", "query", 0, 0, 0),
            ("wrong-owner", "active", "other", "resize", 1920, 1080, 60),
            ("stale-resize", "stale", "paired", "resize", 1920, 1080, 60),
            ("current", "active", "paired", "resize", 1280, 720, 30),
            ("keep-rate", "active", "paired", "resize", 1920, 1080, 0),
            ("rate-only", "active", "paired", "resize", 1280, 720, 60),
            ("size-and-rate", "active", "paired", "resize", 1920, 1080, 60),
            ("minimum", "active", "paired", "resize", 320, 240, 15),
            ("odd-width", "active", "paired", "resize", 1281, 720, 30),
            ("odd-height", "active", "paired", "resize", 1280, 721, 30),
            ("large", "active", "paired", "resize", 8194, 720, 30),
            ("small", "active", "paired", "resize", 1280, 238, 30),
            ("low-rate", "active", "paired", "resize", 1280, 720, 14),
            ("high-rate", "active", "paired", "resize", 1280, 720, 241),
        ]
    ]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
run(
    args.rust_anything.resolve(),
    "app",
    "record",
    ".",
    "--no-traps",
    "--name",
    "live-video-mode" if args.video_mode else "live-capture",
    "--inputs",
    "inputs.jsonl",
    "--",
    "./original.exe",
)
for row in rows:
    expected = str(
        int(row["args"][:2] == ["active", "paired"] and row["args"][2] != "unavailable")
    )
    record = work / "rust/app-cases" / row["name"]
    if not args.video_mode:
        assert record.with_suffix(".stdout").read_text().strip() == expected
    assert "status.code = 0" in record.with_suffix(".toml").read_text()
