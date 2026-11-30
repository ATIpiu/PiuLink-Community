"""Record Sunshine's fractional encoder rate using the Windows codec runtime."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "ffmpeg-include", "avutil", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, required=True, type=Path)
args = p.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="frame-rate-", dir=args.output)).resolve()
source = (args.source / "src/video.h").read_text(encoding="utf8")
first = source.index("inline AVRational framerateX100_to_rational(")
end = source.index("\n  }", first) + len("\n  }")
(work / "frame_rate.inc").write_text(source[first:end])
dll = args.avutil.resolve()
env = dict(os.environ, PATH=os.pathsep.join([str(dll.parent), str(args.cxx.resolve().parent), os.environ["PATH"]]))
def run(*cmd, **kw):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kw)
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-I", args.ffmpeg_include.resolve(), audit / "original.cpp", dll, "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rates = (1, 24, 25, 30, 48, 50, 60, 72, 90, 100, 120)
pairs = {(f, n) for f in rates for n in (0, 99*f, 100*f-1, 100*f, 100*f+1, 101*f)}
pairs.update([(24,2397),(24,2398),(30,2997),(60,5994),(90,8991),(120,11988)])
rows = [{"name": f"rate-{f}-{n}", "args":[str(f),str(n)]} for f,n in sorted(pairs)]
(work / "inputs.jsonl").write_text("".join(json.dumps(r)+"\n" for r in rows))
for executable in ("original.exe", "candidate.exe"):
    if run(work / executable, "60", "5994", capture_output=True, text=True).stdout.strip() != "60000/1001":
        raise RuntimeError(f"{executable} failed NTSC control")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "frame-rate", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
r = json.loads((work / "replay.json").read_text())
assert r["passed"] == r["total"] == len(rows) and not r["skipped"]
print(work / "replay.json")
