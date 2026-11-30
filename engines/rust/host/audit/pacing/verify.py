"""Run the identical packet counts through the shipped Windows DLL and current Rust."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("shipping-dll", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, required=True, type=Path)
args = p.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="pacing-", dir=args.output)).resolve()
dll = args.shipping_dll.resolve()
env = dict(os.environ, PATH=os.pathsep.join([str(dll.parent), str(args.cxx.resolve().parent), os.environ["PATH"]]))
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", audit / "original.cpp", dll, "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rows = []
for size in (0, 272, 512, 1040, 1488, 65536, 65537):
    for blocks in [(1,), (63,64,65), (211,212,212,74), (1023,1023,1023,1023)]:
        rows.append({"name": f"pacing-{len(rows)}", "args": list(map(str, (size,*blocks)))})
(work / "inputs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "pacing", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete pacing replay")
print(work / "replay.json")
