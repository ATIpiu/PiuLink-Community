"""Replay Windows absolute mouse input from the patched Sunshine sources."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for name in ("source", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(dir=args.output, prefix="absolute-pointer-")).resolve()
audit = Path(__file__).resolve().parent


def extract(filename, marker, output, struct=False):
    text = (args.source / "src" / filename).read_text(encoding="utf8")
    start = text.index(marker)
    end = text.index("\n  }" + (";" if struct else ""), start) + (5 if struct else 4)
    (work / output).write_text(text[start:end], encoding="utf8")


extract("platform/common.h", "struct touch_port_t {", "base_port.inc", True)
extract("input.h", "struct touch_port_t: public", "input_port.inc", True)
extract(
    "input.cpp",
    "std::optional<std::pair<float, float>> client_to_touchport(",
    "translate.inc",
)
extract("video.cpp", "input::touch_port_t make_port(", "make_port.inc")
extract(
    "input.cpp",
    "void passthrough(std::shared_ptr<input_t> &input, PNV_ABS_MOUSE_MOVE_PACKET",
    "passthrough.inc",
)
extract("platform/windows/input.cpp", "void abs_mouse(input_t", "windows_abs.inc")
shutil.copyfile(audit / "original.cpp", work / "original.cpp")
(work / "CMakeLists.txt").write_text(
    "cmake_minimum_required(VERSION 3.20)\nproject(pointer LANGUAGES CXX)\n"
    "add_executable(original original.cpp)\ntarget_compile_features(original PRIVATE cxx_std_20)\n"
)


def run(*cmd, **kw):
    return subprocess.run(cmd, cwd=work, check=True, **kw)


run("cmake", "-S", ".", "-B", "build", "-A", "x64")
run("cmake", "--build", "build", "--config", "Release")
shutil.copyfile(work / "build/Release/original.exe", work / "original.exe")
run(
    args.rustc.resolve(),
    "--edition=2021",
    "-O",
    audit / "candidate.rs",
    "-o",
    "candidate.exe",
)
cases = []
layouts = [
    (0, 0, 3840, 2160, 3840, 2160, 1920, 1080),
    (2560, 0, 3840, 2160, 6400, 2160, 1280, 720),
    (0, 379, 2560, 1440, 6400, 2160, 1280, 800),
    (0, 0, 1080, 1920, 3000, 1920, 1920, 1080),
    (700, 1080, 1440, 900, 2560, 1980, 1280, 720),
]
for i, layout in enumerate(layouts):
    for j, (cw, ch) in enumerate([(1280, 720), (3408, 2272), (32767, 32767)]):
        for k, (x, y) in enumerate(
            [
                (0, 0),
                (cw, ch),
                (cw, 0),
                (0, ch),
                (-1, -1),
                (cw + 12 if cw < 32755 else cw - 2, ch + 12 if ch < 32755 else ch - 2),
                (cw // 2, ch // 2),
                (cw // 5, ch // 3),
                (cw // 3, 1),
                (cw - 1, ch // 2),
            ]
        ):
            cases.append((f"layout-{i}-{j}-{k}", [*layout, x, y, cw, ch]))
for i, (cw, ch) in enumerate([(0, 0), (1280, 0), (0, 720)]):
    cases.append((f"invalid-{i}", [*layouts[0], 0, 0, cw, ch]))
cases.append(("before-first-viewport", [*layouts[0][:6], 0, 0, 0, 0, 1280, 720]))
rows = [{"name": name, "args": [*map(str, values), "0"]} for name, values in cases]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(
    tool,
    "app",
    "record",
    ".",
    "--no-traps",
    "--name",
    "absolute-pointer",
    "--inputs",
    "inputs.jsonl",
    "--",
    "./original.exe",
)
with (work / "replay.json").open("w") as report:
    replay = subprocess.run(
        [tool, "app", "replay", ".", "--build", "./candidate.exe", "--json"],
        cwd=work,
        stdout=report,
    )
adjustments = []
for row in rows:
    original = (work / "rust/app-cases" / (row["name"] + ".stdout")).read_text().strip()
    if not (original == "ignored" or len(original.split()) == 2):
        raise RuntimeError("Invalid original result: " + row["name"])
    result = run(
        work / "candidate.exe", *row["args"], capture_output=True, text=True
    ).stdout.strip()
    if original != result:
        corrected = run(
            work / "original.exe",
            *row["args"][:-1],
            "1",
            capture_output=True,
            text=True,
        ).stdout.strip()
        if corrected != result:
            raise RuntimeError(
                f"{row['name']}: original={original} expected={corrected} actual={result}"
            )
        adjustments.append(row["name"])
report = json.loads((work / "replay.json").read_text())
assert (
    report["total"] == len(rows)
    and report["passed"] == len(rows) - len(adjustments)
    and not report["skipped"]
)
assert replay.returncode == (1 if adjustments else 0)
print(
    work,
    report["total"],
    report["passed"],
    len(adjustments),
    "verified boundary corrections",
)
