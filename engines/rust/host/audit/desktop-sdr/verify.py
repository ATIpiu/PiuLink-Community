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
p.add_argument("--hdr", action="store_true", help="Compare P010 against the original PQ shaders")
p.add_argument("--ffmpeg", type=Path, help="Also decode HDR samples captured through NVENC")
p.add_argument("--chroma444", type=int, choices=(8, 10), help="Check packed AYUV or stacked 10-bit 4:4:4")
a = p.parse_args()
if a.hdr and a.chroma444 == 8:
    p.error("8-bit 4:4:4 cannot carry HDR")
mode = ("pq444" if a.hdr else "444-10") if a.chroma444 == 10 else (
    "444" if a.chroma444 == 8 else "pq" if a.hdr else ""
)
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="desktop-sdr-", dir=a.output)).resolve()
audit = Path(__file__).resolve().parent
source = a.source.resolve()
shaders = source / "src_assets/windows/assets/shaders/directx"
(work / "shaders").mkdir()


def expand(name):
    text = (shaders / name).read_text()
    return re.sub(r'^\s*#include\s+"([^"]+)"', lambda m: expand(m[1]), text, flags=re.M)


ps = "_ps_perceptual_quantizer.hlsl" if a.hdr else "_ps_linear.hlsl"
if a.chroma444:
    prefix = "convert_yuv444_planar" if a.chroma444 == 10 else "convert_yuv444_packed"
    pixel = prefix + ("_ayuv" if a.chroma444 == 8 else "")
    shader_files = [prefix + "_vs.hlsl", pixel + ps]
else:
    shader_files = [
        prefix + suffix
        for prefix in ("convert_yuv420_planar_y", "convert_yuv420_packed_uv_type0",
                       "convert_yuv420_packed_uv_type0s")
        for suffix in ("_vs.hlsl", ps)
    ]
for name in shader_files:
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
                        *([mode] if mode else []),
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
    "desktop-" + (mode or "sdr"),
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
if result["total"] != len(cases) or result["skipped"]:
    raise SystemExit(1)
if proc.returncode or result["passed"] != len(cases):
    # The original writes R16_UNORM and the encoder reads its upper ten bits.
    # Rust rounds once to P010. Only a stdout hash difference is eligible
    # for a per-sample comparison; crashes and stderr changes are failures.
    if not (a.hdr or a.chroma444) or not result["failures"] or any(
        p["field"] != "stdout" for f in result["failures"] for p in f["problems"]
    ):
        raise SystemExit(1)

if a.hdr:
    # Uniform scRGB luminance patches provide an independent absolute-luminance check.
    levels = (0.0, 0.01, 0.1, 1.0, 2.5, 5.0, 12.5, 125.0)
    path = work / "nits.rgba16f"
    path.write_bytes(b"".join(struct.pack("<4e", *([levels[x // 8]] * 3), 1)
                              for y in range(height) for x in range(width)))
    for full in (0, 1):
        output = work / f"ramp-{full}.p010"
        run(work / "candidate.exe", path, "64", "48", "64", "48", str(full), "1", "0", mode,
            env=dict(os.environ, PIULINK_REPLAY_PIXELS=str(output)), capture_output=True)
        frame = output.read_bytes()
        codes = [struct.unpack_from("<H", frame, 2 * (8 * i + 4))[0] >> 6 for i in range(len(levels))]
        for level, code in zip(levels, codes):
            p = (level * 80 / 10000) ** (2610 / 16384)
            pq = ((3424 / 4096 + 2413 / 128 * p) / (1 + 2392 / 128 * p)) ** (2523 / 32)
            expected = round(pq * (1023 if full else 876) + (0 if full else 64))
            if abs(code - expected) > 1:
                raise RuntimeError(f"{level * 80:g}-nit patch: expected {expected}, got {code}")
        if any(word & 63 for (word,) in struct.iter_unpack("<H", frame)):
            raise RuntimeError("Nonzero P010 padding")
        print(f"scRGB 0 to 10000 nits, full_range={full}, 10-bit luma={codes}")

    if a.ffmpeg:
        w, h = 320, 240
        patch = w // len(levels)
        path.write_bytes(b"".join(struct.pack("<4e", *([levels[x // patch]] * 3), 1)
                                  for y in range(h) for x in range(w)))
        formats = ((1, "hevc"),) if a.chroma444 else ((1, "hevc"), (2, "obu"))
        for codec, format_name in formats:
            bitstream = work / f"ramp.{format_name}"
            run(work / "candidate.exe", path, str(w), str(h), str(w), str(h), "1", "1", "0", mode,
                env=dict(os.environ, PIULINK_AUDIT_NV12="1", PIULINK_AUDIT_BITSTREAM=str(bitstream),
                         PIULINK_AUDIT_CODEC=str(codec)), capture_output=True)
            decoded = run(a.ffmpeg.resolve(), "-v", "error", "-xerror", "-f", format_name,
                          "-i", bitstream, "-frames:v", "1", "-pix_fmt",
                          "yuv444p10le" if a.chroma444 else "yuv420p10le",
                          "-f", "rawvideo", "pipe:1", capture_output=True).stdout
            if len(decoded) != w * h * (6 if a.chroma444 else 3):
                raise RuntimeError(f"{format_name}: incomplete decoded 10-bit frame")
            samples = [struct.unpack_from("<H", decoded, 2 * (h // 2 * w + patch * i + patch // 2))[0]
                       for i in range(len(levels))]
            if any(abs(actual - ideal) > 3 for actual, ideal in zip(samples, codes)):
                raise RuntimeError(f"{format_name}: HDR grayscale changed: {samples}, reference {codes}")
            print(f"NVENC {format_name} decoded 10-bit luma={samples}")

if a.chroma444 and a.ffmpeg:
    w, h = 320, 240
    source_pixels = work / "chroma-edges.rgba16f"
    source_pixels.write_bytes(
        (struct.pack("<4e", 1.0, 0.02, 0.5, 1) + struct.pack("<4e", 0.01, 0.9, 0.08, 1))
        * (w * h // 2)
    )
    codecs = ((0, "h264"), (1, "hevc")) if a.chroma444 == 8 else ((1, "hevc"),)
    for codec, format_name in codecs:
        bitstream = work / f"chroma-edges.{format_name}"
        raw = work / "chroma-edges.raw"
        run(work / "candidate.exe", source_pixels, str(w), str(h), str(w), str(h), "2", "1", "0", mode,
            env=dict(os.environ, PIULINK_AUDIT_BITSTREAM=str(bitstream), PIULINK_AUDIT_CODEC=str(codec),
                     PIULINK_REPLAY_PIXELS=str(raw)), capture_output=True)
        sixteen = a.chroma444 == 10
        decoded = run(a.ffmpeg.resolve(), "-v", "error", "-xerror", "-f", format_name,
                      "-i", bitstream, "-frames:v", "1", "-pix_fmt",
                      "yuv444p10le" if sixteen else "yuv444p",
                      "-f", "rawvideo", "pipe:1", capture_output=True).stdout
        reference = raw.read_bytes()
        if len(decoded) != w * h * (6 if sixteen else 3):
            raise RuntimeError(f"{format_name}: incomplete 4:4:4 frame")
        for channel in (1, 2):
            for row in (32, 119, 207):
                at = row * w + 32
                expected = []
                actual = []
                for pixel in range(at, at + 32):
                    place = channel * w * h + pixel
                    if sixteen:
                        expected.append(struct.unpack_from("<H", reference, 2 * place)[0] >> 6)
                        actual.append(struct.unpack_from("<H", decoded, 2 * place)[0])
                    else:
                        expected.append(reference[4 * pixel + 2 - channel])
                        actual.append(decoded[place])
                if max(abs(a - e) for a, e in zip(actual, expected)) > 8 * (4 if sixteen else 1):
                    raise RuntimeError(f"{format_name}: decoded 4:4:4 channel {channel}: {actual}, expected {expected}")
        print(f"NVENC {format_name} kept one-pixel-wide color changes on both chroma channels")

checked_bytes = 0
changed_samples = 0
for case in cases:
    frames = []
    for binary in ("original", "candidate"):
        output = work / (binary + ".raw")
        output.unlink(missing_ok=True)
        run(
            work / (binary + ".exe"),
            *case["args"],
            env=dict(os.environ, PIULINK_REPLAY_PIXELS=str(output)),
            capture_output=True,
        )
        frames.append(output.read_bytes())
    w, h = map(int, case["args"][3:5])
    size = w * h * {8: 4, 10: 6}[a.chroma444] if a.chroma444 else w * h * 3 // 2 * (2 if a.hdr else 1)
    if any(len(frame) != size for frame in frames):
        raise RuntimeError("Incomplete planes: " + case["name"])
    if a.chroma444:
        output = work / "planar.raw"
        output.unlink(missing_ok=True)
        run(
            work / "candidate.exe",
            *case["args"],
            env=dict(os.environ, PIULINK_AUDIT_RAW="1", PIULINK_REPLAY_PIXELS=str(output)),
            capture_output=True,
        )
        if a.chroma444 == 8:
            planar = b"".join(frames[0][channel::4] for channel in (2, 1, 0))
        else:
            planar = b"".join(struct.pack("<H", word >> 6)
                             for (word,) in struct.iter_unpack("<H", frames[0]))
        if output.read_bytes() != planar:
            raise RuntimeError("4:4:4 CPU plane mismatch: " + case["name"])
    if frames[0] != frames[1]:
        if a.chroma444:
            raise RuntimeError("4:4:4 pixel mismatch: " + case["name"])
        if not a.hdr:
            raise RuntimeError("NV12 pixel mismatch: " + case["name"])
        for (old,), (new,) in zip(*(struct.iter_unpack("<H", frame) for frame in frames)):
            if new & 63 or abs(new - old) > 64:
                raise RuntimeError(f"{case['name']}: P010 word {old} became {new}")
            changed_samples += old != new
    checked_bytes += len(frames[0])
print(f"{len(cases)} complete frames, {checked_bytes} bytes compared, "
      f"{changed_samples} P010 samples differ by one code")
