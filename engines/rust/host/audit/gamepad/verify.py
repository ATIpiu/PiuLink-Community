"""Record report packing from the original Windows input backend with RustAnything."""
import argparse
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for name in ("source", "cxx", "candidate", "rust-anything", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
source = args.source.resolve()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="gamepad-", dir=args.output)).resolve()

input_cpp = (source / "src/platform/windows/input.cpp").read_text(encoding="utf-8")
common = (source / "src/platform/common.h").read_text(encoding="utf-8")

def function(name):
    start = re.search(r"(?m)^[ \t]*(?:static )?[^\r\n]+ " + name + r"\(", input_cpp).start()
    return input_cpp[start:input_cpp.index("\n  }", start) + len("\n  }")]

constants = re.findall(r"(?m)^  constexpr std::uint32_t \w+ = 0x[0-9A-Fa-f]+;", common)
scale = [line for line in input_cpp.splitlines() if "constexpr float EARTH_G =" in line or line.startswith(("#define MPS2_TO_DS4_ACCEL(", "#define DPS_TO_DS4_GYRO(", "#define APPLY_CALIBRATION("))]
state = re.search(r"(?ms)^  struct gamepad_state_t \{.*?^  \};", common)[0]
names = ("x360_buttons", "x360_update_state", "ds4_dpad", "ds4_buttons", "ds4_special_buttons",
         "to_ds4_triggerX", "to_ds4_triggerY", "ds4_update_state", "ds4_update_motion")
(work / "sunshine_reports.h").write_text("\n".join([*constants, *scale, state, *(function(name) for name in names)]))

def run(*cmd, **kwargs):
    env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-DNOMINMAX",
    "-I", work, "-I", source / "third-party/ViGEmClient/include",
    "-I", source / "third-party/moonlight-common-c/src",
    audit / "original.cpp", "-o", "original.exe")
shutil.copyfile(args.candidate, work / "candidate.exe")
cases = []
for flags, manual, axes in itertools.product(
    (0, 1, 2, 3, 4, 5, 6, 8, 9, 10, 12, 15, 0x20, 0x400, 0xF3FF, 0x800,
     0x100000, 0x200000, 0x2f0420, 0xffffffff),
    (0, 1),
    ((0, 0, 0, 0), (-32768, -32768, 32767, 32767), (32767, -32766, -12000, 23000),
     (-10, -20, 10, 20)),
):
    packet = struct.pack(">I", 30) + struct.pack("<IHHHHHBBhhhhHHH", 12, 0x1a, 3, 8, 0x14,
        flags & 65535, (flags >> 4) & 255, flags & 255, *axes, 0x9c, flags >> 16, 0x55)
    for kind, motion in ((1, (0.0, 9.80665, 0.0)), (2, (145.75, -966.5, 4500.125))):
        cases.append(dict(name=f"case-{len(cases):03}", args=[packet.hex(), str(manual), str(kind), *map(str, motion)]))
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "controller-reports",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
for case in cases:
    record = work / "rust/app-cases" / case["name"]
    if ("status.code = 0" not in record.with_suffix(".toml").read_text()
        or len(record.with_suffix(".stdout").read_text().split()) != 18):
        raise RuntimeError("Incomplete original gamepad report: " + case["name"])
with (work / "replay.json").open("w") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(cases) or result["total"] != len(cases) or result["skipped"]:
    raise RuntimeError("Incomplete gamepad replay")
print(work / "replay.json", result["passed"], result["total"], result["skipped"])
