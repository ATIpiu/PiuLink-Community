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
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
run(
    args.rust_anything.resolve(),
    "app",
    "record",
    ".",
    "--no-traps",
    "--name",
    "live-capture",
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
    assert record.with_suffix(".stdout").read_text().strip() == expected
    assert "status.code = 0" in record.with_suffix(".toml").read_text()
