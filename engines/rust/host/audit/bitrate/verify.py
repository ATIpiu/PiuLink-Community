"""Record the as-shipped bitrate callback, including malformed and legacy requests."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="bitrate-", dir=args.output)).resolve()
source = (args.source / "src/stream.cpp").read_text(encoding="utf-8")
start = source.index("server->map(0x55A0")
end = source.index("} else if (operation == 2", start)
adaptive = source.index("} else if (operation == 3", end)
close = source.index("});", adaptive) + 3
(work / "rate.inc").write_text(source[start:end] + source[adaptive:close])

def run(*cmd, **kw):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kw)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work,
    audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
cases = [(13, 1, v, 8) for v in [0, 1, 499, 500, 501, 35000, 149999, 150000, 150001, 2**32-1]]
cases += [(p, 1, 35000, n) for p in [1, 12, 13, 14] for n in [0, 4, 7, 9, 12]]
cases += [(p, 1, 499, 8) for p in [1, 12, 14]]
cases += [(13, 99, 35000, 8)]
cases += [(13, 3, value, 8) for value in [0, 1, 2, 255, 2**32-1]]
cases += [(protocol, 3, 1, length) for protocol, length in
          [(12, 8), (14, 8), (13, 0), (13, 4), (13, 7), (13, 9), (13, 12)]]
rows = [{"name": f"bitrate-{i}", "args": list(map(str, case))} for i, case in enumerate(cases)]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--name", "bitrate", "--no-traps", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
report = json.loads((work / "replay.json").read_text())
assert report["passed"] == report["total"] == len(rows) and report["skipped"] == 0
print(work / "replay.json")
