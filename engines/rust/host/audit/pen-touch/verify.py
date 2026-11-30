"""Replay Sunshine's Windows pointer transitions and polar pen conversion."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for option in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{option}", type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="pen-touch-", dir=args.output)).resolve()
source = (args.source / "src/platform/windows/input.cpp").read_text(encoding="utf-8")
start = source.index("  void populate_common_pointer_info(")
end = source.index("\n  // Active pointer interactions", start)
(work / "pointer.inc").write_text(source[start:end])
start = source.index("    if (pen.tilt != LI_TILT_UNKNOWN")
end = source.index("    if (!inject_synthetic_pointer_input", start)
(work / "tilt.inc").write_text(source[start:end])
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rows = [
    {"name": "edges-" + tape, "args": ["events", tape]}
    for tape in ("132", "06", "0006", "00133320", "135332", "134", "04", "137", "007", "1340132", "132015334")
]
rows.extend(
    {"name": f"tilt-{tilt}-{rotation}", "args": ["tilt", str(tilt), str(rotation)]}
    for tilt, rotation in itertools.product((0, 1, 5, 30, 35, 45, 60, 75, 89, 90), (0, 1, 15, 45, 89, 90, 105, 135, 180, 225, 270, 315, 359))
)
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "pen-touch", "--inputs", "inputs.jsonl", "--", str(work / "original.exe"))
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError(f"incomplete pen/touch replay: {work / 'replay.json'}")
print(f"{len(rows)} pointer transitions and tilt cases; {work / 'replay.json'}")
