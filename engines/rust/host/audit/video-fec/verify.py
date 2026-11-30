"""Record Sunshine's block splitting and parity selection, including short final packets."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, required=True, type=Path)
p.add_argument("--shipping-dll", type=Path, help="piulink_nvenc_rate.dll from the corresponding legacy Windows suite")
args = p.parse_args()
src = (args.source / "src/stream.cpp").read_text(encoding="utf-8")
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="video-fec-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def section(start, stop):
    begin = src.index(start)
    return src[begin:src.index(stop, begin)]

native_link = []
if "PlFrameLayout layout {};" in src:
    if not args.shipping_dll:
        p.error("this source calls pl_frame_layout in the original shipping DLL; specify --shipping-dll")
    dll = args.shipping_dll.resolve()
    env["PATH"] = str(dll.parent) + os.pathsep + env["PATH"]
    native_link = ["-DDEVICE_ACCESS", dll]
    start = "PlFrameLayout layout {};"
else:
    start = "constexpr auto MAX_FEC_BLOCKS"
(work / "blocks.inc").write_text(section(start, "      try {"))
(work / "repair.inc").write_text(section("auto payload_size = payload.size();", "auto nr_shards = data_shards + parity_shards;"))

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", *native_link, "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rows = []
frames = 0
for size, pct, floor, full in itertools.product((272, 1040, 1488), (1, 10, 20, 50, 100, 255), (0, 1, 2), (False, True)):
    cap = 25500 // (100 + pct)
    counts = {1, 2, 3, 7, 90, 255, 849, 1023, 1024, 2047, 4092}
    for n in range(1, 5):
        counts.update((n * cap - 1, n * cap, n * cap + 1))
    fields = [size, pct, floor, size if full else 33, *sorted(counts)]
    rows.append({"name": f"layout-{len(rows)}", "args": list(map(str, fields))})
    frames += len(counts)
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "video-fec", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete video FEC replay")
print(f"{frames} frame layouts; {work / 'replay.json'}")
