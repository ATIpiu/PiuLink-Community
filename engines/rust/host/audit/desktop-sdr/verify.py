"""Record original Windows pixel shaders and replay the Rust Host pixel conversion on a D3D11 GPU."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "ffmpeg-include", "candidate", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
a = p.parse_args()
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="desktop-sdr-", dir=a.output)).resolve()
audit = Path(__file__).resolve().parent
source = a.source.resolve()
shaders = source / "src_assets/windows/assets/shaders/directx"
(work / "shaders").mkdir()


def expand(name):
    text = (shaders / name).read_text()
    return re.sub(r'^\s*#include\s+"([^"]+)"', lambda m: expand(m[1]), text, flags=re.M)


for prefix in (
    "convert_yuv420_planar_y",
    "convert_yuv420_packed_uv_type0",
    "convert_yuv420_packed_uv_type0s",
):
    for suffix in ("_vs.hlsl", "_ps_linear.hlsl"):
        name = prefix + suffix
        (work / "shaders" / name).write_text(expand(name))
for name in ("video_colorspace.h", "video_colorspace.cpp"):
    shutil.copyfile(source / "src" / name, work / name)
(work / "video.h").write_text(
    "#pragma once\nnamespace video { struct config_t { int encoderCscMode, dynamicRange; }; }\n"
)
(work / "logging.h").write_text(
    '#include <cassert>\n#include <iostream>\nstruct log_line { ~log_line(){ std::cerr<<"\\n"; } };\n#define BOOST_LOG(level) (log_line{}, std::cerr)\n'
)
shutil.copyfile(audit / "original.cpp", work / "original.cpp")
(work / "CMakeLists.txt").write_text(f"""cmake_minimum_required(VERSION 3.20)
project(desktop_sdr LANGUAGES CXX)
add_executable(original original.cpp video_colorspace.cpp)
target_compile_features(original PRIVATE cxx_std_20)
target_compile_options(original PRIVATE "$<$<CXX_COMPILER_ID:MSVC>:/utf-8>")
target_compile_definitions(original PRIVATE NOMINMAX)
target_include_directories(original PRIVATE "{a.ffmpeg_include.resolve().as_posix()}")
target_link_libraries(original PRIVATE d3d11 d3dcompiler)
""")


def run(*args, **kwargs):
    return subprocess.run(args, cwd=work, check=True, **kwargs)


run("cmake", "-S", ".", "-B", "build", "-A", "x64")
run("cmake", "--build", "build", "--config", "Release")
shutil.copyfile(work / "build/Release/original.exe", work / "original.exe")
shutil.copyfile(a.candidate, work / "candidate.exe")
width, height = 64, 48
palette = (
    -0.25,
    0,
    0.0001,
    0.003,
    0.0032,
    0.009,
    0.038,
    0.15,
    0.37,
    0.67,
    1.0,
    1.7,
    2.85,
    3.25,
    7.5,
)


def rgb(x, y, pattern):
    if pattern == "patches":
        return tuple(
            palette[(x // 8 + 3 * (y // 8) + k * 4) % len(palette)] for k in range(3)
        )
    return tuple(
        palette[(5 * x + 3 * y + k * (x ^ y)) % len(palette)] for k in range(3)
    )


for pattern in ("patches", "edges"):
    (work / (pattern + ".rgba16f")).write_bytes(
        b"".join(
            struct.pack("<4e", *rgb(x, y, pattern), 1)
            for y in range(height)
            for x in range(width)
        )
    )
cases = []
for pattern in ("patches", "edges"):
    for label, w, h, rotation in (
        ("native", 64, 48, 0),
        ("down", 32, 24, 0),
        ("up", 128, 96, 0),
        ("bars", 96, 48, 0),
        ("rot90", 48, 64, 1),
        ("rot180", 64, 48, 2),
        ("rot270", 48, 64, 3),
        ("tail", 66, 48, 0),
    ):
        for csc in range(4):
            white = (1, 1 / 3, 0.5, 0.8)[csc]
            cases.append(
                dict(
                    name=f"{pattern}-{label}-csc{csc}",
                    args=[
                        str(work / (pattern + ".rgba16f")),
                        *map(str, (width, height, w, h, csc, white, rotation)),
                    ],
                )
            )
(work / "inputs.jsonl").write_text("".join(json.dumps(c) + "\n" for c in cases))
tool = a.rust_anything.resolve()
run(
    tool,
    "app",
    "record",
    ".",
    "--no-traps",
    "--name",
    "desktop-sdr",
    "--inputs",
    "inputs.jsonl",
    "--",
    "./original.exe",
)
for case in cases:
    record = work / "rust/app-cases" / case["name"]
    if (
        not re.fullmatch(
            rb"[a-f0-9]{16}\s*", record.with_suffix(".stdout").read_bytes()
        )
        or "status.code = 0" not in record.with_suffix(".toml").read_text()
    ):
        raise RuntimeError("Invalid original GPU recording: " + case["name"])
with (work / "replay.json").open("w") as report:
    proc = subprocess.run(
        [tool, "app", "replay", ".", "--build", "./candidate.exe", "--json"],
        cwd=work,
        stdout=report,
    )
result = json.loads((work / "replay.json").read_text())
print(work, result["passed"], result["total"], result["skipped"], flush=True)
if proc.returncode or result["passed"] != len(cases) or result["skipped"]:
    raise SystemExit(1)

checked_bytes = 0
for case in cases:
    frames = []
    for binary in ("original", "candidate"):
        output = work / (binary + ".nv12")
        output.unlink(missing_ok=True)
        run(
            work / (binary + ".exe"),
            *case["args"],
            env=dict(os.environ, PIULINK_REPLAY_PIXELS=str(output)),
            capture_output=True,
        )
        frames.append(output.read_bytes())
    w, h = map(int, case["args"][3:5])
    if len(frames[0]) != w * h * 3 // 2 or frames[0] != frames[1]:
        raise RuntimeError("NV12 pixel mismatch: " + case["name"])
    checked_bytes += len(frames[0])
print(f"{len(cases)} complete NV12 frames, {checked_bytes} matching bytes")
