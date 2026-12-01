"""Record the original pointer masks and viewport rotation without a live desktop."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for name in ("source", "cxx", "candidate", "rust-anything", "output"):
    parser.add_argument("--" + name, required=True, type=Path)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
source = args.source / "src/platform/windows"
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="dda-", dir=args.output)).resolve()
environment = dict(os.environ, PATH=os.pathsep.join([str(args.cxx.resolve().parent), os.environ["PATH"]]))

def extract(file, start, end, suffix=""):
    source_code = (source / file).read_text(encoding="utf8")
    a = source_code.index(start)
    return source_code[a: source_code.index(end, a) + len(suffix)]

(work / "original-pointer.inc").write_text(extract(
    "display_vram.cpp", "  util::buffer_t<std::uint8_t> make_cursor_xor_image(",
    "\n  }\n", "\n  }\n") + extract(
    "display_vram.cpp", "  util::buffer_t<std::uint8_t> make_cursor_alpha_image(",
    "\n  }\n", "\n  }\n"), encoding="utf8")
(work / "original-viewport.inc").write_text(extract(
    "display.h", "  class gpu_cursor_t {", "\n  };", "\n  };"), encoding="utf8")

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=environment, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work,
    audit / "original.cpp", "-o", "original.exe")
random_bytes = random.Random(8042)
rows = []
for shape, rotation, (x, y), (width, height) in product(
    [1, 2, 4], range(4), [(0, 0), (-7, 3), (1917, 1070), (42, 58)], [(8, 2), (16, 9), (32, 16)]
):
    if shape == 1:
        pitch = width // 8
        rows_in_buffer = height * 2
        data = random_bytes.randbytes(pitch * rows_in_buffer)
    else:
        pitch = width * 4
        rows_in_buffer = height
        data = bytearray(random_bytes.randbytes(pitch * height))
        if shape == 4:
            for i in range(3, len(data), 4):
                data[i] = random_bytes.choice((0, 255))
    case = [shape, width, rows_in_buffer, pitch, data.hex(), rotation, x, y]
    rows.append({"name": f"{shape}-{rotation}-{x}-{y}-{width}-{height}", "args": list(map(str, case))})
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "dda-cursor", "--inputs",
    "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf8") as report:
    run(tool, "app", "replay", ".", "--build", args.candidate.resolve(), "--json", stdout=report)
report = json.loads((work / "replay.json").read_text())
assert report["passed"] == report["total"] == len(rows) and not report["skipped"], report
print(work / "replay.json")
