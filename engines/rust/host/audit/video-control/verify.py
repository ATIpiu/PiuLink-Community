"""Compare observable events from the original stream.cpp callbacks with Rust."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
src = (args.source / "src/stream.cpp").read_text(encoding="utf-8")
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="video-control-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def section(first, stop):
    start = src.index(first)
    return src[start:src.index(stop, start)]

(work / "packet_types.inc").write_text(section("constexpr int IDX_START_A", "namespace asio"))
(work / "callbacks.inc").write_text(section("server->map(packetTypes[IDX_REQUEST_IDR_FRAME]",
                                            "server->map(packetTypes[IDX_INPUT_DATA]"))

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
cases = [(0x0301, a, b, n) for a, b in [(0, 0), (9, 17), (17, 9), (-1, 2), (2**63-1, -2**63)]
         for n in (16, 24)]
cases += [(kind, 0, 0, n) for kind in (0x0302, 0x0200, 0x0206, 0xffff) for n in (0, 2, 16, 24)]
rows = [{"name": f"event-{i}", "args": list(map(str, case))} for i, case in enumerate(cases)]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--name", "video-control", "--no-traps", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete video control replay")
print(work / "replay.json")
